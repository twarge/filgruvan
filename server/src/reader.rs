//! Takes the text out of documents, for the search in `words`.
//!
//! What opens a document made by a stranger may end up doing what the stranger
//! wants, and this server holds the key to everyone's files. So a process of
//! its own does it, a new one for each document, which can reach nothing but
//! that document: see deploy/linux/filgruvan-reader@.service. The server sends
//! it the document through a socket and gets its text back.
//!
//! A document comes after a line with its length. The answer is a line, `read`
//! and the length of the text that follows, or `cannot` and why. Without
//! either, the document was too much for it. Neither side waits for the other
//! to close the socket: on a Mac, the news of that can get lost.

use crate::{
    app::App,
    crypto::{new_id, sha256},
    db::now,
    error::{Error, Result},
    model::{self, NewObject, texts},
    store::chunks,
    words::LONGEST_TEXT,
};
use futures_util::stream::{self, Stream, StreamExt};
use std::{
    collections::HashSet,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

pub const SOCKET: &str = "/run/filgruvan-reader.sock";
/// Larger ones are mostly pictures.
pub const LARGEST: u64 = 100_000_000;
/// What a file in a Word document may grow to. It is all in memory.
const LARGEST_PART: usize = 100_000_000;
/// After this, what was found so far has to do.
const PATIENCE: Duration = Duration::from_secs(40);

// MARK: - The reader

fn length(input: &mut impl Read) -> io::Result<u64> {
    let mut line = vec![];
    for byte in input.take(20).bytes() {
        match byte? {
            b'\n' => break,
            digit => line.push(digit),
        }
    }
    let length = String::from_utf8(line).ok().and_then(|line| line.parse().ok());
    length.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a document begins with its length"))
}

/// Reads one document from `input` and answers.
pub fn answer(mut input: impl Read + Send, mut output: impl Write) -> io::Result<()> {
    let size = length(&mut input)?.min(LARGEST);
    let mut input = input.take(size);
    let mut start = vec![];
    input.by_ref().take(1024).read_to_end(&mut start)?;
    let text = if start.windows(5).any(|part| part == b"%PDF-") {
        pages(Read::chain(&start[..], input))
    } else {
        let mut data = start;
        input.read_to_end(&mut data)?;
        Ok(if data.starts_with(b"PK") { zipped(&data) } else if data.starts_with(b"{\\rtf") { rich(&data) } else { String::new() })
    };
    match text {
        Ok(text) => {
            let text = text.replace('\0', " ");
            let text = &text[..text.floor_char_boundary(LONGEST_TEXT)];
            write!(output, "read {}\n{text}", text.len())?;
        }
        Err(why) => writeln!(output, "cannot {why}")?,
    }
    output.flush()
}

/// A PDF's text, from Poppler. Empty if it is locked or damaged.
fn pages(mut document: impl Read + Send) -> std::result::Result<String, String> {
    let mut child = Command::new("pdftotext")
        .args(["-q", "-enc", "UTF-8", "-nopgbrk", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "pdftotext isn’t installed".into(),
            _ => format!("pdftotext doesn’t start: {e}"),
        })?;
    let (mut to, mut from) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let started = Instant::now();
    let (text, status) = std::thread::scope(|scope| {
        scope.spawn(move || {
            _ = io::copy(&mut document, &mut to);
            drop(to);
            // If it wanted no more, whoever sends this still has to get rid of it.
            _ = io::copy(&mut document, &mut io::sink());
        });
        let (send, parts) = mpsc::channel();
        scope.spawn(move || {
            let mut part = [0; 1 << 16];
            while let Ok(length @ 1..) = from.read(&mut part) {
                if send.send(part[..length].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut text = vec![];
        let mut ended = false;
        while text.len() < LONGEST_TEXT && !ended {
            match parts.recv_timeout(PATIENCE.saturating_sub(started.elapsed())) {
                Ok(part) => text.extend(part),
                Err(e) => ended = e == mpsc::RecvTimeoutError::Disconnected || break,
            }
        }
        if !ended {
            _ = child.kill();
        }
        drop(parts);
        (text, child.wait())
    });
    match status.map_err(|e| e.to_string())?.code() {
        // None if it crashed or was stopped. 1 and 3: it can't or mustn't be read.
        None | Some(0 | 1 | 3) => Ok(String::from_utf8_lossy(&text).into_owned()),
        Some(code) => Err(format!("pdftotext ended with {code}")),
    }
}

fn number<const N: usize>(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..at.checked_add(N)?)?;
    Some(bytes.iter().rev().fold(0, |sum, &byte| sum << 8 | byte as usize))
}

/// The files in a ZIP archive: names, and where each is, by its last pages.
fn members(archive: &[u8]) -> Vec<(String, u16, &[u8])> {
    let mut found = vec![];
    let from = archive.len().saturating_sub(65_557);
    let Some(end) = archive[from..].windows(4).rposition(|part| part == b"PK\x05\x06") else { return found };
    let mut member = || {
        let mut at = number::<4>(archive, from + end + 16)?;
        while archive.get(at..at + 4)? == b"PK\x01\x02" && found.len() < 10_000 {
            let [name, extra, comment] = [28, 30, 32].map(|field| number::<2>(archive, at + field));
            let (name, method, size) = (name?, number::<2>(archive, at + 10)?, number::<4>(archive, at + 20)?);
            let local = number::<4>(archive, at + 42)?;
            let text = String::from_utf8_lossy(archive.get(at + 46..at + 46 + name)?).into_owned();
            if let Some(start) = number::<2>(archive, local + 26).zip(number::<2>(archive, local + 28)).map(|(a, b)| local + 30 + a + b)
                && let Some(data) = archive.get(start..start.saturating_add(size))
            {
                found.push((text, method as u16, data));
            }
            at += 46 + name + extra? + comment?;
        }
        Some(())
    };
    member();
    found
}

/// The text of a Word or OpenDocument file: XML in a ZIP archive.
fn zipped(archive: &[u8]) -> String {
    // The text first, then what stands around it.
    let rank = |name: &str| {
        let word = ["document", "footnotes", "endnotes", "comments", "header", "footer"];
        match name.strip_prefix("word/") {
            _ if name == "content.xml" => Some(0),
            Some(part) if part.ends_with(".xml") && !part.contains('/') => word.iter().position(|start| part.starts_with(start)),
            _ => None,
        }
    };
    let mut parts: Vec<_> = members(archive).into_iter().filter_map(|m| Some((rank(&m.0)?, m))).collect();
    parts.sort_by_key(|(rank, _)| *rank);
    let mut text = String::new();
    for (_, (name, method, data)) in parts {
        if text.len() >= LONGEST_TEXT {
            break;
        }
        let xml = match method {
            0 => data.to_vec(),
            // One that grows too large, or is damaged, counts up to there.
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, LARGEST_PART).unwrap_or_else(|e| e.output),
            _ => continue,
        };
        written(&String::from_utf8_lossy(&xml), name != "content.xml", &mut text);
        text.push('\n');
    }
    text
}

/// What is to be read in XML. In Word's, only `t` holds text. In OpenDocument's
/// everything does, but what was deleted is still there.
fn written(xml: &str, is_word: bool, text: &mut String) {
    let (mut rest, mut inside, mut deleted) = (xml, !is_word, false);
    while !rest.is_empty() && text.len() < LONGEST_TEXT {
        let Some(open) = rest.find('<') else { break };
        if inside && !deleted {
            unescape(&rest[..open], text);
        }
        rest = &rest[open..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
            continue;
        }
        if let Some(raw) = rest.strip_prefix("<![CDATA[") {
            let end = raw.find("]]>").unwrap_or(raw.len());
            if inside && !deleted {
                text.push_str(&raw[..end]);
            }
            rest = raw.get(end + 3..).unwrap_or("");
            continue;
        }
        let mut quote = None;
        let end = rest.find(|c| match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                false
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                false
            }
            None => c == '>',
        });
        let Some(end) = end else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let (closes, alone) = (tag.starts_with('/'), tag.ends_with('/'));
        let name = tag.trim_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        match name.split_once(':').map_or(name, |(_, name)| name) {
            "t" if is_word => inside = !closes && !alone,
            "tracked-changes" => deleted = !closes && !alone,
            _ if deleted => {}
            "p" | "h" | "br" | "cr" | "line-break" if closes || alone => text.push('\n'),
            "tab" | "s" if !closes => text.push(' '),
            _ => {}
        }
    }
}

fn unescape(raw: &str, text: &mut String) {
    let mut parts = raw.split('&');
    text.push_str(parts.next().unwrap_or(""));
    for part in parts {
        let Some((name, after)) = part.split_once(';') else {
            text.push_str(part);
            continue;
        };
        let code = name.strip_prefix('#').and_then(|n| match n.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => n.parse().ok(),
        });
        text.push(match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => code.and_then(char::from_u32).unwrap_or(' '),
        });
        text.push_str(after);
    }
}

/// The text of an RTF file.
fn rich(data: &[u8]) -> String {
    /// Groups that hold no text of the document.
    const OTHER: &[&str] = &[
        "fonttbl", "colortbl", "stylesheet", "info", "pict", "objdata", "themedata", "colorschememapping", "datastore", "latentstyles",
        "listtable", "listoverridetable", "rsidtbl", "generator", "filetbl", "revtbl", "xmlnstbl", "fldinst", "nonshppict", "template",
    ];
    /// Bytes from 0x80 on in Windows' Western letters, where they aren't Latin 1.
    const WINDOWS: [char; 32] = [
        '€', ' ', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', ' ', 'Ž', ' ', ' ', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š',
        '›', 'œ', ' ', 'ž', 'Ÿ',
    ];
    let letter = |byte: u8| if (0x80..0xa0).contains(&byte) { WINDOWS[byte as usize - 0x80] } else { byte as char };
    // Whether a group is left out, and how many letters stand in for a \u.
    let (mut now, mut groups) = ((false, 1usize), vec![]);
    let (mut text, mut at, mut standing_in, mut half) = (String::new(), 0, 0, None);
    while at < data.len() && text.len() < LONGEST_TEXT {
        let byte = data[at];
        at += 1;
        let mut found = None;
        match byte {
            b'{' => {
                groups.push(now);
                standing_in = 0;
            }
            b'}' => {
                now = groups.pop().unwrap_or(now);
                standing_in = 0;
            }
            b'\r' | b'\n' => {}
            b'\\' => {
                let Some(&next) = data.get(at) else { break };
                if !next.is_ascii_alphabetic() {
                    at += 1;
                    match next {
                        b'\'' => {
                            let code = data.get(at..at + 2).and_then(|code| std::str::from_utf8(code).ok());
                            found = code.and_then(|code| u8::from_str_radix(code, 16).ok()).map(letter);
                            at += 2;
                        }
                        b'*' => now.0 = true,
                        b'~' => found = Some(' '),
                        b'_' => found = Some('-'),
                        b'\\' | b'{' | b'}' => found = Some(next as char),
                        b'\r' | b'\n' => found = Some('\n'),
                        _ => {}
                    }
                } else {
                    let length = |from: usize, is: fn(&u8) -> bool| data[from..].iter().take_while(|&b| is(b)).count();
                    let name = std::str::from_utf8(&data[at..at + length(at, u8::is_ascii_alphabetic)]).unwrap();
                    at += name.len();
                    let sign = usize::from(data.get(at) == Some(&b'-'));
                    let digits = length(at + sign, u8::is_ascii_digit);
                    let value = (digits > 0).then(|| std::str::from_utf8(&data[at..at + sign + digits]).unwrap().parse::<i32>().unwrap_or(0));
                    if digits > 0 {
                        at += sign + digits;
                    }
                    at += usize::from(data.get(at) == Some(&b' '));
                    match (name, value) {
                        ("u", Some(code)) => {
                            let unit = code as u16;
                            match char::decode_utf16(half.take().into_iter().chain([unit])).last() {
                                Some(Ok(c)) if now.0 => _ = c,
                                Some(Ok(c)) => text.push(c),
                                _ => half = Some(unit),
                            }
                            standing_in = now.1;
                        }
                        ("uc", Some(count)) => now.1 = count.clamp(0, 16) as usize,
                        ("bin", Some(count)) => at = at.saturating_add(count.max(0) as usize),
                        ("par" | "line" | "sect" | "page" | "row", _) => found = Some('\n'),
                        ("tab" | "cell" | "emspace" | "enspace", _) => found = Some(' '),
                        ("emdash", _) => found = Some('—'),
                        ("endash", _) => found = Some('–'),
                        ("lquote", _) => found = Some('‘'),
                        ("rquote", _) => found = Some('’'),
                        ("ldblquote", _) => found = Some('“'),
                        ("rdblquote", _) => found = Some('”'),
                        (name, _) if OTHER.contains(&name) => now.0 = true,
                        _ => {}
                    }
                }
            }
            _ => found = Some(letter(byte)),
        }
        if let Some(c) = found {
            if standing_in > 0 {
                standing_in -= 1;
            } else if !now.0 {
                text.push(c);
            }
        }
    }
    text
}

// MARK: - The server's side

#[derive(Debug)]
pub enum Failure {
    /// There is no reader, or it lacks something. That may be mended.
    Cannot(String),
    /// It gave up on this document.
    GaveUp,
    /// The document couldn't be had from the store.
    Store(Error),
}

fn away(e: io::Error) -> Failure {
    Failure::Cannot(e.to_string())
}

/// Has a document of this size read, which comes in pieces.
async fn ask(
    socket: &Path, size: u64, mut document: impl Stream<Item = Result<Vec<u8>>> + Unpin + Send,
) -> std::result::Result<String, Failure> {
    let mut stream = BufReader::new(UnixStream::connect(socket).await.map_err(away)?);
    let asked = async {
        let mut start = Some(format!("{size}\n").into_bytes());
        while let Some(part) = match start.take() {
            Some(start) => Some(Ok(start)),
            None => document.next().await,
        } {
            // If it wants no more, it may have answered all the same.
            if stream.write_all(&part.map_err(Failure::Store)?).await.is_err() {
                break;
            }
        }
        let mut line = String::new();
        (&mut stream).take(1024).read_line(&mut line).await.map_err(|_| Failure::GaveUp)?;
        let length = match line.trim_end().split_once(' ') {
            Some(("read", length)) => length.parse().ok().filter(|&length| length <= LONGEST_TEXT).ok_or(Failure::GaveUp)?,
            Some(("cannot", why)) => return Err(Failure::Cannot(why.to_owned())),
            _ => return Err(Failure::GaveUp),
        };
        let mut text = vec![0; length];
        stream.read_exact(&mut text).await.map_err(|_| Failure::GaveUp)?;
        String::from_utf8(text).map_err(|_| Failure::GaveUp)
    };
    tokio::time::timeout(PATIENCE * 2, asked).await.unwrap_or(Err(Failure::GaveUp))
}

/// Whether the reader works, tried with a small PDF.
pub async fn check(socket: &Path) -> std::result::Result<(), String> {
    const SAMPLE: &str = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
        3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>endobj\n\
        4 0 obj<</Length 41>>stream\nBT /F 12 Tf 20 100 Td (Everything) Tj ET \nendstream endobj\n\
        5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";
    match ask(socket, SAMPLE.len() as u64, stream::iter([Ok(SAMPLE.into())])).await {
        Ok(text) if text.trim() == "Everything" => Ok(()),
        Ok(text) => Err(format!("it read “{}” in place of “Everything”", text.trim())),
        Err(Failure::Cannot(why)) => Err(why),
        Err(_) => Err("it ended without an answer".into()),
    }
}

/// Has one document of the store read.
async fn read(app: &App, document: &texts::Waiting) -> std::result::Result<String, Failure> {
    let parts = stream::iter(0..chunks(document.size)).then(|index| {
        let (app, contents) = (app.clone(), document.contents.clone());
        async move { app.io(move |store| store.open(&contents)?.read_chunk(index)).await }
    });
    ask(&app.config.document_reader, document.size, Box::pin(parts)).await
}

/// Keeps the text of a document. An empty one is kept too, so that nothing
/// looks for it again.
async fn keep(app: &App, contents: String, text: String) -> Result<()> {
    let hash = model::content_hash((!text.is_empty()).then(|| sha256(text.as_bytes())).as_ref().map(|h| &h[..]));
    let new = NewObject { id: new_id(), size: text.len() as u64, hash: Some(hash) };
    // Known to the database first, as one to be purged, so that nothing stays
    // behind unnoticed.
    let row = (new.id.clone(), new.size, now(), new.hash.clone());
    app.db.run(move |tx| Ok(tx.execute("INSERT INTO objects (id, size, created_at, dropped_at, hash) VALUES (?1, ?2, ?3, ?3, ?4)", row)?)).await?;
    let object = new.id.clone();
    app.io(move |store| store.write_whole(&object, text.as_bytes())).await?;
    app.db.run(move |tx| texts::add_text(tx, &contents, &new.id)).await?;
    app.words.text_added();
    Ok(())
}

/// Reads all documents that have no text and changed after `since`. Those that
/// can't be read for now stay as they are, for a later round. Says how far it
/// got, how many it read, and what it lacked.
async fn round(app: &App, since: i64) -> Result<(i64, usize, Option<String>)> {
    let (waiting, reached) = app.words.run(move |db| texts::waiting(db, since)).await?;
    let (mut trouble, mut skipped, mut read_now) = (None, HashSet::new(), 0);
    for document in waiting {
        // It may lack what one kind needs. No use in sending it all of them.
        if skipped.contains(&document.ending) {
            continue;
        }
        let mut lacks = |why| {
            trouble = Some(why);
            skipped.insert(document.ending.clone());
        };
        let text = match read(app, &document).await {
            // The machine may just have been short of something.
            Err(Failure::GaveUp) => read(app, &document).await,
            other => other,
        };
        match text {
            Ok(text) => {
                keep(app, document.contents, text).await?;
                read_now += 1;
            }
            // It is the document's fault only if others can be read.
            Err(Failure::GaveUp) => match check(&app.config.document_reader).await {
                Ok(()) => {
                    tracing::warn!("the document {} can't be read, so it is found by name only", document.contents);
                    keep(app, document.contents, String::new()).await?;
                }
                Err(why) => lacks(why),
            },
            Err(Failure::Cannot(why)) => lacks(why),
            Err(Failure::Store(Error::Unavailable(why))) => return Err(Error::Unavailable(why)),
            // It may just have been deleted. If not, `verify` reports it.
            Err(Failure::Store(e)) => tracing::warn!("the document {}: {e:?}", document.contents),
        }
    }
    Ok((reached, read_now, trouble))
}

/// Has every document read, for as long as the server runs.
pub async fn follow(app: App) {
    let mut changes = app.db.changes();
    // Where the last round got to, and from when on all are due again.
    let (mut reached, mut again) = (0, Instant::now());
    loop {
        if again <= Instant::now() {
            (reached, again) = (0, Instant::now() + Duration::from_secs(3600));
        }
        match round(&app, reached).await {
            // Nothing to read says nothing about the reader.
            Ok((now, 0, None)) => reached = now,
            Ok((now, _, trouble)) => {
                reached = now;
                let is_new = app.words.set_trouble(trouble.clone());
                if trouble.is_some() {
                    again = again.min(Instant::now() + Duration::from_secs(300));
                } else if is_new {
                    // Now the others can be read as well.
                    again = Instant::now();
                }
                if is_new && let Some(why) = trouble {
                    tracing::warn!("some documents are found by name only, as {} says: {why}", app.config.document_reader.display());
                }
            }
            Err(e) => {
                tracing::warn!("the documents to read: {e:?}");
                again = Instant::now();
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
        }
        tokio::select! {
            changed = changes.changed() => if changed.is_err() { return },
            () = tokio::time::sleep(again.saturating_duration_since(Instant::now())) => {}
        }
        // Changes seldom come alone.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(document: &[u8]) -> String {
        let mut answered = vec![];
        answer(&[format!("{}\n", document.len()).as_bytes(), document].concat()[..], &mut answered).unwrap();
        let answered = String::from_utf8(answered).unwrap();
        let (line, text) = answered.split_once('\n').unwrap();
        assert_eq!(line, format!("read {}", text.len()));
        text.to_owned()
    }

    /// An archive as Word writes one, with lengths that may be wrong.
    fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let (mut data, mut central) = (vec![], vec![]);
        for (name, text) in files {
            let packed = miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 6);
            let at = data.len() as u32;
            let sizes = [[0; 4], (packed.len() as u32).to_le_bytes(), (text.len() as u32).to_le_bytes()].concat();
            let names = [(name.len() as u16).to_le_bytes(), [0; 2]].concat();
            data.extend([b"PK\x03\x04\x14\0\0\0\x08\0\0\0\0\0", &sizes[..], &names, name.as_bytes(), &packed].concat());
            central.extend([b"PK\x01\x02\x14\0\x14\0\0\0\x08\0\0\0\0\0", &sizes[..], &names, &[0; 10], &at.to_le_bytes(), name.as_bytes()].concat());
        }
        let at = data.len() as u32;
        data.extend(central);
        data.extend([&b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0"[..], &at.to_le_bytes(), &[0; 2]].concat());
        data
    }

    #[test]
    fn word_and_opendocument_are_read() {
        let word = archive(&[
            ("word/header1.xml", "<w:hdr><w:p><w:r><w:t>Head</w:t></w:r></w:p></w:hdr>"),
            ("word/media/document.xml", "<w:t>no</w:t>"),
            ("word/styles.xml", "<w:t>no</w:t>"),
            ("word/document2.xml", r#"<?xml version="1.0"?><w:document a="x>y"><w:p><w:r><w:t xml:space="preserve">Smith &amp; S</w:t></w:r><w:r><w:t>&#246;ns</w:t></w:r><w:r><w:tab/><w:delText>gone</w:delText><w:instrText>PAGE</w:instrText><w:t/></w:r></w:p>
                <w:p><w:r><w:t>Årsredovisning</w:t></w:r></w:p></w:document>"#),
        ]);
        assert_eq!(text_of(&word).split_whitespace().collect::<Vec<_>>(), ["Smith", "&", "Söns", "Årsredovisning", "Head"]);
        assert!(text_of(&word).contains("Smith & Söns \n"));
        let open = archive(&[("content.xml", "<office:text><!-- <a> --><text:tracked-changes><text:p>gone</text:p></text:tracked-changes>\
            <text:h>One</text:h><text:p>two<text:s/>three<text:line-break/><![CDATA[<four>]]></text:p></office:text>")]);
        assert_eq!(text_of(&open), "One\ntwo three\n<four>\n\n");
    }

    #[test]
    fn rtf_is_read() {
        let rtf = br"{\rtf1\ansi\ansicpg1252{\fonttbl\f0 Helvetica;}{\*\expandedcolortbl;;}{\info{\title no}}\f0\fs24 \'c5rs\u228 ?redovisning\
\uc0\u8220 A\{b\}\'94\par{\field{\*\fldinst{HYPERLINK no}}{\fldrslt link}} {\pict\bin3 }}}}\u-10179 \u-8704 end}";
        assert_eq!(text_of(rtf), "Årsäredovisning\n“A{b}”\nlink 😀end");
    }

    #[test]
    fn nonsense_says_nothing() {
        let good = archive(&[("word/document.xml", "<w:t>words</w:t>")]);
        for end in 0..good.len() {
            text_of(&good[..end]);
        }
        // Every byte wrong once, so that every length is.
        for at in 0..good.len() {
            for wrong in [0, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[at] = wrong;
                text_of(&bad);
            }
        }
        for text in ["", "PK", "PK\x05\x06", "{\\rtf", "{\\rtf1 \\", "{\\rtf1 \\'", "{\\rtf1 \\'z\u{e9}", "{\\rtf1}}}} \\bin99999999999 x", "{\\rtf1 \\u-", "\u{0}"] {
            text_of(text.as_bytes());
        }
        assert_eq!(text_of(b"not a document"), "");
        // A small archive that grows without end.
        let bomb = archive(&[("word/document.xml", &format!("<w:t>{}</w:t>", "a ".repeat(LONGEST_TEXT)))]);
        assert_eq!(text_of(&bomb).len(), LONGEST_TEXT);
    }

    /// Where Poppler is installed, as it is on a server.
    #[test]
    fn a_missing_program_is_said() {
        let mut answered = vec![];
        answer(&b"20\n%PDF-1.4 and no more"[..], &mut answered).unwrap();
        let has_it = Command::new("pdftotext").arg("-v").output().is_ok();
        assert!(answered.starts_with(if has_it { &b"read 0\n"[..] } else { "cannot pdftotext isn’t installed\n".as_bytes() }), "{answered:?}");
    }

    #[tokio::test]
    async fn a_reader_may_fail() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s");
        let send = async |how: fn(std::os::unix::net::UnixStream)| {
            _ = std::fs::remove_file(&socket);
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let one = std::thread::spawn(move || how(listener.accept().unwrap().0));
            // More than fits in the socket, to someone who may not want it.
            let parts = [b"{\\rtf1 well}".to_vec(), vec![b' '; 4 << 20]];
            let answer = ask(&socket, parts.concat().len() as u64, stream::iter(parts.map(Ok))).await;
            one.join().unwrap();
            answer
        };
        assert_eq!(send(|s| answer(&s, &s).unwrap()).await.unwrap().trim(), "well");
        assert!(matches!(send(drop).await, Err(Failure::GaveUp)));
        assert!(matches!(send(|mut s| s.write_all(b"read 5\nwel").unwrap()).await, Err(Failure::GaveUp)));
        assert!(matches!(send(|mut s| s.write_all(b"read 1\n\xff").unwrap()).await, Err(Failure::GaveUp)));
        let lacks = |mut s: std::os::unix::net::UnixStream| {
            let size = length(&mut s).unwrap();
            io::copy(&mut (&s).take(size), &mut io::sink()).unwrap();
            s.write_all(b"cannot do it\n").unwrap();
        };
        assert!(matches!(send(lacks).await, Err(Failure::Cannot(why)) if why == "do it"));
        std::fs::remove_file(&socket).unwrap();
        assert!(matches!(ask(&socket, 0, stream::empty()).await, Err(Failure::Cannot(_))));
    }
}
