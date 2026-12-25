//! Search by what is in files.
//!
//! `reader` takes the text out of documents, and plain text is read right here.
//! Texts are objects in the store like any other, so encrypted. An index of
//! their words gives away nearly as much as they do, so that is only ever in
//! memory, and made again when the server starts. See docs/content-search.md.

use crate::{
    app::App,
    error::{Error, Result},
    store::{Store, StoreError},
};
use rusqlite::{Connection, Transaction, params};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::sync::Notify;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Of one file. What comes after that isn't found.
pub const LONGEST_TEXT: usize = 1 << 20;
/// Documents that the text is taken out of. No tables, code or data:
/// this is for language.
pub const DOCUMENTS: &[&str] = &[".pdf", ".docx", ".rtf", ".odt"];
/// What needs no taking out.
pub const PLAIN: &[&str] = &[".txt", ".text", ".md", ".markdown"];
/// More letters than this in a row are no word.
const LONGEST_WORD: usize = 40;

// MARK: - Words

fn is_wide(c: char) -> bool {
    // Thai, kana and Chinese characters, which are written without spaces.
    matches!(c, '\u{e00}'..='\u{e7f}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// The words of a text as they are written, and where they start.
fn runs(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = 0;
    std::iter::from_fn(move || {
        let is_part = |c: char| c.is_alphanumeric() || is_combining_mark(c);
        let start = rest + text[rest..].find(is_part)?;
        let wide = text[start..].chars().next().is_some_and(is_wide);
        let end = text[start..].find(|c: char| !is_part(c) || (is_wide(c) != wide && !is_combining_mark(c)));
        rest = end.map_or(text.len(), |end| start + end);
        Some((start, &text[start..rest]))
    })
}

/// How a word is compared: without case, accents, or the looks of its letters.
fn key(word: &str) -> String {
    use caseless::Caseless;
    word.nfkd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).default_case_fold().nfkd()
        .filter(|c| c.is_alphanumeric() || is_combining_mark(*c)).collect()
}

/// A word without spaces around it is found by any two characters in it.
fn pairs(key: &str) -> impl Iterator<Item = &str> {
    let ends: Vec<usize> = key.char_indices().map(|(at, _)| at).chain([key.len()]).collect();
    (0..ends.len() - 1).map(move |n| &key[ends[n]..ends[(n + 2).min(ends.len() - 1)]])
}

/// Each word of a text once, as the index takes them.
fn words_of(text: &str) -> String {
    let mut words = BTreeSet::new();
    for (_, run) in runs(text) {
        let key = key(run);
        if run.starts_with(is_wide) {
            words.extend(pairs(&key).map(str::to_owned));
        } else if key.chars().count() <= LONGEST_WORD {
            words.insert(key);
        }
    }
    words.into_iter().collect::<Vec<_>>().join(" ")
}

/// What someone looks for in texts.
pub struct Wanted(Vec<String>);

impl Wanted {
    /// None if it is too little to look for.
    pub fn new(text: &str) -> Option<Self> {
        let words: Vec<String> = runs(text).map(|(_, run)| key(run)).filter(|key| !key.is_empty()).collect();
        words.iter().any(|w| w.starts_with(is_wide) || w.chars().nth(1).is_some()).then_some(Self(words))
    }

    /// In the index's own language: all of the words, or what starts with them.
    pub fn query(&self) -> String {
        let mut terms = vec![];
        for word in &self.0 {
            let mut parts: Vec<&str> = if word.starts_with(is_wide) { pairs(word).collect() } else { vec![word] };
            if word.starts_with(is_wide) && parts.len() > 1 {
                // The last is one character, which the pair before it has.
                parts.pop();
            }
            // Nearly every text has a word that starts with some letter.
            let whole = !word.starts_with(is_wide) && word.chars().nth(1).is_none();
            terms.extend(parts.iter().map(|part| format!("\"{part}\"{}", if whole { "" } else { "*" })));
        }
        terms.join(" AND ")
    }

    fn has(&self, run: &str) -> bool {
        let key = key(run);
        self.0.iter().any(|w| if w.starts_with(is_wide) { key.contains(&**w) } else if w.chars().nth(1).is_none() { key == *w } else { key.starts_with(&**w) })
    }

    /// A line of the text around the first of the words. Every other piece of
    /// it is one of them, from the second on.
    pub fn line(&self, text: &str) -> Option<Vec<String>> {
        const BEFORE: usize = 30;
        const AFTER: usize = 130;
        // A longer word says more than an “a” somewhere before it.
        let longest = Self(self.0.iter().max_by_key(|w| w.len()).cloned().into_iter().collect());
        let (first, _) = runs(text).find(|(_, run)| longest.has(run))?;
        let start = text[..first].char_indices().rev().take(BEFORE).last().map_or(first, |(at, _)| at);
        // Not from the middle of a word.
        let start = if start == 0 { 0 } else { text[start..first].find(char::is_whitespace).map_or(start, |at| start + at) };
        let end = text[first..].char_indices().nth(AFTER).map_or(text.len(), |(at, _)| first + at);
        let part = &text[start..end];
        let (mut pieces, mut done) = (vec![String::new()], 0);
        for (at, run) in runs(part).filter(|(_, run)| self.has(run)) {
            pieces.last_mut().unwrap().push_str(&part[done..at]);
            pieces.extend([run.to_owned(), String::new()]);
            done = at + run.len();
        }
        pieces.last_mut().unwrap().push_str(&part[done..]);
        for piece in &mut pieces {
            *piece = one_line(piece);
        }
        if start > 0 {
            pieces[0] = format!("…{}", pieces[0].trim_start());
        }
        if end < text.len() {
            pieces.last_mut().unwrap().push('…');
        }
        Some(pieces)
    }
}

fn one_line(text: &str) -> String {
    let mut line = String::new();
    for c in text.chars().map(|c| if c.is_control() || c.is_whitespace() { ' ' } else { c }) {
        if c != ' ' || !line.ends_with(' ') {
            line.push(c);
        }
    }
    line
}

/// Whether this is something people wrote, and not numbers or data.
fn is_language(text: &str) -> bool {
    let (mut all, mut letters) = (0, 0);
    for word in text.split_whitespace().take(20_000) {
        let length = word.chars().count();
        all += length;
        let is_word = length <= LONGEST_WORD && !word.contains(|c: char| c.is_ascii_digit());
        if is_word || word.contains(is_wide) {
            letters += word.chars().filter(|c| c.is_alphabetic() || is_combining_mark(*c)).count();
        }
    }
    letters > 0 && letters * 5 >= all * 2
}

/// A plain text in the encodings that are still around. None if it is none.
fn decode(data: &[u8]) -> Option<String> {
    let wide = |of: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&data[2..].chunks_exact(2).map(|pair| of([pair[0], pair[1]])).collect::<Vec<_>>())
    };
    let text = match (data, std::str::from_utf8(data)) {
        ([0xff, 0xfe, ..], _) => wide(u16::from_le_bytes),
        ([0xfe, 0xff, ..], _) => wide(u16::from_be_bytes),
        (_, Ok(text)) => text.trim_start_matches('\u{feff}').to_owned(),
        // Cut off in the middle of a character.
        (_, Err(e)) if e.error_len().is_none() => String::from_utf8_lossy(&data[..e.valid_up_to()]).into_owned(),
        _ => data.iter().map(|&byte| byte as char).collect(),
    };
    (!text.contains('\0')).then_some(text)
}

/// A text from the store: one that was taken out, or a plain text itself.
pub fn read(store: &Store, object: &str) -> std::result::Result<Option<String>, StoreError> {
    let object = store.open(object)?;
    if object.size == 0 {
        return Ok(None);
    }
    let mut data = object.read_chunk(0)?;
    data.truncate(LONGEST_TEXT);
    Ok(decode(&data))
}

/// The same of a file that may be anything: only what is text beyond doubt.
pub fn read_if_text(store: &Store, object: &str) -> std::result::Result<Option<String>, StoreError> {
    let object = store.open(object)?;
    if object.size == 0 {
        return Ok(None);
    }
    let mut data = object.read_chunk(0)?;
    data.truncate(LONGEST_TEXT);
    let is_text = match std::str::from_utf8(&data) {
        Ok(_) => true,
        // Cut off in the middle of a character, or in UTF-16, which says so.
        Err(e) => (e.error_len().is_none() && object.size > data.len() as u64) || data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]),
    };
    Ok(if is_text { decode(&data) } else { None })
}

// MARK: - The index

/// A connection of its own, so that nobody waits for a search or for the index
/// to grow. It has the database too, which alone knows who may see what.
pub struct Words {
    connection: Arc<Mutex<Connection>>,
    ready: AtomicBool,
    added: Notify,
    /// Why documents can't be read now.
    trouble: Mutex<Option<String>>,
}

/// How far the index has come.
#[derive(Default, Clone, Copy)]
struct Reached {
    seq: i64,
    text: i64,
}

struct Unread {
    node: String,
    contents: String,
    object: String,
}

#[derive(Serialize)]
pub struct Counts {
    /// Files whose words can be found.
    pub read: i64,
    /// Documents that are yet to be read.
    pub waiting: i64,
    pub trouble: Option<String>,
}

impl Words {
    pub fn open(database: &Path) -> std::result::Result<Self, String> {
        let open = || {
            let connection = Connection::open(database)?;
            connection.busy_timeout(Duration::from_secs(10))?;
            // Nothing of it may reach the disk, not even while it sorts.
            connection.execute_batch(
                "PRAGMA temp_store = MEMORY; ATTACH ':memory:' AS words;
                 CREATE TABLE words.files (id INTEGER PRIMARY KEY, node TEXT NOT NULL UNIQUE, contents TEXT NOT NULL, empty INTEGER NOT NULL);
                 CREATE VIRTUAL TABLE words.texts_index USING fts5(words, content='', contentless_delete=1, detail=none, tokenize='ascii');",
            )?;
            Ok::<_, rusqlite::Error>(connection)
        };
        let connection = open().map_err(|e| format!("the index of words: {e}"))?;
        Ok(Self { connection: Arc::new(Mutex::new(connection)), ready: AtomicBool::new(false), added: Notify::new(), trouble: Mutex::default() })
    }

    /// Whether all texts were read since the server started.
    pub fn is_ready(&self) -> bool {
        self.ready.load(Relaxed)
    }

    /// Tells it of a new text. That is no change to the file.
    pub fn text_added(&self) {
        self.added.notify_one();
    }

    pub async fn run<T: Send + 'static>(&self, work: impl FnOnce(&Transaction) -> Result<T> + Send + 'static) -> Result<T> {
        let connection = self.connection.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut connection = connection.lock().unwrap_or_else(|e| e.into_inner());
            let tx = connection.transaction()?;
            let result = work(&tx)?;
            tx.commit()?;
            Ok(result)
        });
        task.await.map_err(|e| Error::Internal(format!("a task of the index failed: {e}")))?
    }

    /// Says whether that is new.
    pub fn set_trouble(&self, trouble: Option<String>) -> bool {
        let mut known = self.trouble.lock().unwrap_or_else(|e| e.into_inner());
        let is_new = *known != trouble;
        *known = trouble;
        is_new
    }

    pub async fn counts(&self) -> Result<Counts> {
        let trouble = self.trouble.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.run(|db| {
            let waiting = format!(
                "SELECT count(*) FROM nodes n JOIN versions v ON v.id = n.version WHERE n.trashed_at IS NULL AND {}",
                without_text()
            );
            let one = |sql: &str| db.query_row(sql, (), |r| r.get(0));
            Ok(Counts { read: one("SELECT count(*) FROM words.files WHERE NOT empty")?, waiting: one(&waiting)?, trouble })
        })
        .await
    }
}

fn is_called(endings: &[&str]) -> String {
    let each: Vec<String> = endings.iter().map(|ending| format!("n.name_key LIKE '%{ending}'")).collect();
    format!("({})", each.join(" OR "))
}

/// Of `nodes n` and `versions v`: a document whose text is yet to come.
pub fn without_text() -> String {
    format!(
        "n.kind = 'file' AND v.size BETWEEN 1 AND {} AND {}
         AND NOT EXISTS (SELECT 1 FROM texts t WHERE t.contents = v.object)",
        crate::reader::LARGEST,
        is_called(DOCUMENTS)
    )
}

/// Files that have a text the index doesn't know, and how far that goes.
fn unread(db: &Connection, since: Reached) -> Result<(Vec<Unread>, Reached)> {
    let reached = Reached {
        seq: db.query_row("SELECT value FROM meta WHERE key = 'seq'", (), |r| r.get(0))?,
        text: db.query_row("SELECT coalesce(max(id), 0) FROM texts", (), |r| r.get(0))?,
    };
    let mut query = db.prepare_cached(&format!(
        "SELECT n.id, v.object, coalesce(t.object, v.object) FROM nodes n JOIN versions v ON v.id = n.version
             LEFT JOIN texts t ON t.contents = v.object LEFT JOIN words.files f ON f.node = n.id
         WHERE n.zone IN (SELECT id FROM spaces UNION SELECT folder FROM grants) AND n.seq > ?1 AND n.kind = 'file'
             AND (t.id IS NOT NULL OR {}) AND f.contents IS NOT v.object
         UNION SELECT n.id, v.object, t.object FROM texts t JOIN versions v ON v.object = t.contents
             JOIN nodes n ON n.id = v.node AND n.version = v.id LEFT JOIN words.files f ON f.node = n.id
         WHERE t.id > ?2 AND f.contents IS NOT v.object",
        is_called(PLAIN)
    ))?;
    let rows = query.query_map((since.seq, since.text), |r| Ok(Unread { node: r.get(0)?, contents: r.get(1)?, object: r.get(2)? }))?;
    Ok((rows.collect::<rusqlite::Result<_>>()?, reached))
}

fn forget(db: &Connection, id: i64) -> Result<()> {
    db.prepare_cached("DELETE FROM words.texts_index WHERE rowid = ?1")?.execute([id])?;
    db.prepare_cached("DELETE FROM words.files WHERE id = ?1")?.execute([id])?;
    Ok(())
}

/// Takes the words out of what was deleted or has other contents by now.
/// Until then no search finds them, as it compares the contents.
fn forget_old(db: &Connection) -> Result<()> {
    let mut old = db.prepare(
        "SELECT id FROM words.files f WHERE NOT EXISTS
             (SELECT 1 FROM nodes n JOIN versions v ON v.id = n.version WHERE n.id = f.node AND v.object = f.contents)",
    )?;
    let old: Vec<i64> = old.query_map((), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    old.into_iter().try_for_each(|id| forget(db, id))
}

fn add(db: &Connection, file: &Unread, words: &str) -> Result<()> {
    use rusqlite::OptionalExtension;
    let known = db.prepare_cached("SELECT id FROM words.files WHERE node = ?1")?.query_row([&file.node], |r| r.get(0)).optional()?;
    if let Some(id) = known {
        forget(db, id)?;
    }
    db.prepare_cached("INSERT INTO words.files (node, contents, empty) VALUES (?1, ?2, ?3)")?
        .execute(params![file.node, file.contents, words.is_empty()])?;
    if !words.is_empty() {
        db.prepare_cached("INSERT INTO words.texts_index (rowid, words) VALUES (last_insert_rowid(), ?1)")?.execute([words])?;
    }
    Ok(())
}

async fn catch_up(app: &App, since: Reached) -> Result<Reached> {
    let (files, reached) = app.words.run(move |db| unread(db, since)).await?;
    let mut files = files.into_iter().peekable();
    while files.peek().is_some() {
        // A few at a time, so that the store has time for others.
        let some: Vec<Unread> = files.by_ref().take(8).collect();
        let texts = some.into_iter().map(async |file| {
            let object = file.object.clone();
            let words = app.io(move |store| Ok(read(store, &object)?.filter(|text| is_language(text)).map(|text| words_of(&text)))).await;
            match words {
                Ok(words) => Ok((file, words.unwrap_or_default())),
                Err(Error::Unavailable(why)) => Err(Error::Unavailable(why)),
                Err(e) => {
                    // It may just have been deleted. If not, `verify` reports it.
                    tracing::warn!("the text of {}: {e:?}", file.contents);
                    Ok((file, String::new()))
                }
            }
        });
        let texts = futures_util::future::join_all(texts).await.into_iter().collect::<Result<Vec<_>>>()?;
        app.words.run(move |db| texts.iter().try_for_each(|(file, words)| add(db, file, words))).await?;
    }
    Ok(reached)
}

/// Keeps the index as the files are, for as long as the server runs.
pub async fn follow(app: App) {
    const HOUR: Duration = Duration::from_secs(3600);
    let mut changes = app.db.changes();
    let (mut reached, mut swept) = (Reached::default(), std::time::Instant::now());
    loop {
        match catch_up(&app, reached).await {
            Ok(now) => {
                reached = now;
                if !app.words.ready.swap(true, Relaxed) {
                    tracing::info!("the words of all texts are in the index");
                }
            }
            Err(e) => {
                tracing::warn!("the index of words: {e:?}");
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
        }
        tokio::select! {
            changed = changes.changed() => if changed.is_err() { return },
            () = app.words.added.notified() => {}
            () = tokio::time::sleep(HOUR) => {}
        }
        // Changes seldom come alone.
        tokio::time::sleep(Duration::from_millis(500)).await;
        if swept.elapsed() > HOUR {
            swept = std::time::Instant::now();
            if let Err(e) = app.words.run(|db| forget_old(db)).await {
                tracing::warn!("the index of words: {e:?}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(text: &str, asked: &str) -> bool {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE VIRTUAL TABLE t USING fts5(words, content='', contentless_delete=1, detail=none, tokenize='ascii')").unwrap();
        db.execute("INSERT INTO t (rowid, words) VALUES (1, ?1)", [words_of(text)]).unwrap();
        let Some(wanted) = Wanted::new(asked) else { return false };
        let found = db.prepare("SELECT 1 FROM t WHERE t MATCH ?1").unwrap().exists([wanted.query()]).unwrap();
        assert!(!found || wanted.line(text).is_some(), "{asked} is found, but not shown");
        found
    }

    #[test]
    fn words_are_found_as_people_type_them() {
        let text = "Årsredovisning för 2025: the MERGER with Nordvik-Karlsson closes on ﬁrst Friday. Straße, l’été.";
        for asked in ["årsredovisning", "arsredovisning", "merger", "mer", "friday merger", "nordvik-karlsson", "karl", "first", "STRASSE", "ete",
            "2025", "årsr 2025", "“merger”", "merger*", "a\u{30a}rs"] {
            assert!(finds(text, asked), "{asked}");
        }
        for asked in ["erger", "merger monday", "redovisning", "", "-", "m", "\"", "merger b", "NOT merger x"] {
            assert!(!finds(text, asked), "{asked}");
        }
        // One letter only counts as a whole word, beside another.
        assert!(finds("plan b", "plan b") && !finds("plan books", "plan b"));
    }

    #[test]
    fn writing_without_spaces_is_found_by_its_parts() {
        let text = "2026年度の予算計画について、がんばる。แผนงบประมาณ";
        for asked in ["予算", "予算計画", "計画", "画", "予", "2026年度", "がん", "งบ"] {
            assert!(finds(text, asked), "{asked}");
        }
        for asked in ["予画", "東京"] {
            assert!(!finds(text, asked), "{asked}");
        }
    }

    #[test]
    fn a_line_shows_the_words() {
        let line = |text: &str, asked: &str| Wanted::new(asked).unwrap().line(text).unwrap();
        assert_eq!(line("The Merger\n\n with Nordvik", "nord merg"), ["The ", "Merger", " with ", "Nordvik", ""]);
        let long = format!("{} the merger closes {}", "before ".repeat(50), "after ".repeat(50));
        let pieces = line(&long, "merger");
        assert!(pieces[0].starts_with("…before") && pieces[0].ends_with(" the ") && pieces[1] == "merger" && pieces[2].ends_with('…'), "{pieces:?}");
        assert!(pieces.concat().chars().count() < 200);
        assert!(Wanted::new("other").unwrap().line("The merger").is_none());
    }

    #[test]
    fn only_language_counts() {
        for text in ["Dear Ann, the invoice 2025-113 of 12,500.00 is due on 1 May.", "予算計画について", "Привет, мир", "Kurz"] {
            assert!(is_language(text), "{text}");
        }
        let data = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9wcXJzdHV2d3h5eg==\n".repeat(9);
        for text in ["", "  \n", "1.5, 2.25, 3.125\n4.5, 5.5, 6.5", "0011 beef 9a0f 77c1 4e00 1b2c", &data] {
            assert!(!is_language(text), "{text}");
        }
    }

    #[test]
    fn old_encodings_are_read() {
        assert_eq!(decode("\u{feff}Plån".as_bytes()).unwrap(), "Plån");
        assert_eq!(decode(b"\xff\xfeP\0l\0\xe5\0n\0").unwrap(), "Plån");
        assert_eq!(decode(b"Pl\xe5n").unwrap(), "Plån");
        assert_eq!(decode(&"Plå".as_bytes()[..3]).unwrap(), "Pl");
        assert!(decode(b"a\0b").is_none());
    }
}
