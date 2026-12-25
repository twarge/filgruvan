//! What agents such as Claude may read for the person who connected them.
//!
//! `Reach` is that person's `Access` with less in it: no shared space that
//! administrators keep from agents, nothing with a label that they barred,
//! nothing in the trash, and nothing outside the folders the person picked. All that an agent is given goes through
//! `Reach::may_see`, and nothing else decides it. See docs/agents.md.

use super::*;
use crate::words::{DOCUMENTS, PLAIN, Wanted};
use serde_json::json;

/// Where the rules are among the server's own notes.
pub const RULES: &str = "agents";
/// What each tool is called. Administrators can switch off all but the first.
pub const TOOLS: &[&str] = &["who_am_i", "list_folder", "search", "get_item", "read_text", DOWNLOAD];
pub const DOWNLOAD: &str = "download_file";
/// Folders that one agent can be limited to.
pub const MOST_FOLDERS: usize = 100;
/// How many a search looks at before it gives up on finding enough of them.
const FAR: usize = 2000;

/// What administrators allow. All of it is off until one says otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rules {
    /// Whether agents can connect and read at all.
    pub on: bool,
    /// Whether the audit log also keeps the words that agents search for.
    #[serde(default)]
    pub words: bool,
    /// Tools that are switched off.
    #[serde(default)]
    pub without: BTreeSet<String>,
    /// Shared spaces that agents may read, by their ids. A new one isn't among them.
    #[serde(default)]
    pub spaces: BTreeSet<String>,
    /// Labels, such as CUI, of what agents may not read. At first there are none.
    #[serde(default)]
    pub barred: BTreeSet<String>,
    /// Agents that people can connect.
    #[serde(default = "known_ones")]
    pub clients: Vec<Client>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Client {
    /// The address of what it says about itself, or an id that was made here.
    pub id: String,
    pub name: String,
    /// Where it may have people sent back to. Not kept here if it says so itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirects: Vec<String>,
}

impl Client {
    /// Whether it says itself where people are sent back to.
    pub fn describes_itself(&self) -> bool {
        self.id.starts_with("https://")
    }
}

fn known_ones() -> Vec<Client> {
    let one = |name: &str, id: &str| Client { id: id.into(), name: name.into(), redirects: vec![] };
    vec![
        one("Claude", "https://claude.ai/oauth/mcp-oauth-client-metadata"),
        one("Claude Code", "https://claude.ai/oauth/claude-code-client-metadata"),
    ]
}

impl Default for Rules {
    fn default() -> Self {
        Self { on: false, words: false, without: BTreeSet::new(), spaces: BTreeSet::new(), barred: BTreeSet::new(), clients: known_ones() }
    }
}

impl Rules {
    /// Whether agents could read or do what they couldn't by these others.
    pub fn loosen(&self, was: &Self) -> bool {
        let is_known = |client: &Client| was.clients.contains(client);
        self.on
            && (!was.on
                || !self.spaces.is_subset(&was.spaces)
                || !was.without.is_subset(&self.without)
                || !was.barred.is_subset(&self.barred)
                || !self.clients.iter().all(is_known))
    }

    pub fn has_tool(&self, name: &str) -> bool {
        TOOLS.contains(&name) && !self.without.contains(name)
    }

    pub fn client(&self, id: &str) -> Option<&Client> {
        self.clients.iter().find(|client| client.id == id)
    }
}

pub fn rules(db: &Connection) -> Result<Rules> {
    match meta(db, RULES)? {
        None => Ok(Rules::default()),
        // Never the defaults in their place: those could allow an agent that was taken off.
        Some(text) => serde_json::from_str(&text).map_err(|e| Error::Internal(format!("the rules for agents: {e}"))),
    }
}

/// Keeps new rules, with a line in the audit log if they are any different.
pub fn set_rules(db: &Connection, by: &By, new: &Rules) -> Result<()> {
    if let Some(tool) = new.without.iter().find(|tool| !TOOLS[1..].contains(&tool.as_str())) {
        return Err(Error::Invalid(format!("There is no tool “{tool}” to switch off.")));
    }
    let was = rules(db)?;
    let known = labels::every(db)?;
    if let Some(label) = new.barred.difference(&was.barred).find(|label| !known.contains(label.as_str())) {
        return Err(Error::Invalid(format!("This server has no label “{label}”.")));
    }
    if was != *new {
        let words = if new.on { "on" } else { "off" };
        Entry::new(Event::SetAgents, by).with("was", &was).with("now", new).saying(words).save(db)?;
        crate::db::set_meta(db, RULES, &serde_json::to_string(new).unwrap())?;
    }
    Ok(())
}

// MARK: - What an agent sees

/// Folders that an agent is limited to. None if its person set no limit.
pub type Folders = Option<BTreeSet<String>>;

pub struct Reach {
    access: Access,
    folders: Folders,
    /// Labels of what it may not see, as `name_key` has them.
    barred: HashSet<String>,
}

/// Where the text of a file is: an object in the store.
#[derive(Debug, Clone, PartialEq)]
pub enum Text {
    /// Taken out of a document.
    Taken(String),
    /// The file itself, which is called a plain text.
    Plain(String),
    /// Perhaps in the file itself, if that turns out to be text.
    Perhaps(String),
    /// Nowhere, and why.
    None(&'static str),
}

impl Reach {
    pub fn of(db: &Connection, user: &User, rules: &Rules, folders: Folders, from: Origin) -> Result<Self> {
        let mut access = Access::of(db, user)?.from(from);
        // Also a folder of such a space that is shared by itself.
        let mut query = db.prepare_cached(
            "SELECT n.id, n.space FROM nodes n JOIN spaces s ON s.id = n.space
             WHERE s.owner IS NULL AND n.id IN (SELECT value FROM json_each(?1))",
        )?;
        for row in query.query_map([access.ids()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (zone, space) = row?;
            if !rules.spaces.contains(&space) {
                access.zones.remove(&zone);
                access.tops.remove(&zone);
            }
        }
        Ok(Self { access, folders, barred: rules.barred.iter().map(|label| name_key(label)).collect() })
    }

    pub fn by(&self) -> &By {
        self.access.by()
    }

    pub fn kept_from(&self) -> Option<String> {
        self.access.kept_from()
    }

    /// Whether its person picked folders for it.
    pub fn is_limited(&self) -> bool {
        self.folders.is_some()
    }

    /// Whether the agent may know of an item that its person can see. The one
    /// place that decides this, for lists, searches, details and texts alike.
    fn may_see(&self, db: &Connection, item: &Item) -> Result<bool> {
        let line = line_of(db, &item.id)?;
        let is_in = |folders: &BTreeSet<String>| line.iter().any(|step| folders.contains(&step.id));
        if line.iter().any(|step| step.trashed) || !self.folders.as_ref().is_none_or(is_in) {
            return Ok(false);
        }
        // Also if only a folder that it is in has the label, and it another one.
        if !self.barred.is_empty() {
            for step in &line {
                if labels::of(db, &step.id)?.is_some_and(|label| self.barred.contains(&name_key(&label))) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// One item, as `model::item` has it. Anything else doesn't exist.
    pub fn item(&self, db: &Connection, id: &str) -> Result<Item> {
        let item = item(db, &self.access, id)?;
        if !self.may_see(db, &item)? {
            self.access.kept_from.replace(Some(item.id));
            return Err(Error::NotFound);
        }
        Ok(item)
    }

    /// What is at the top: the folders it is limited to, or all its person has.
    pub fn top(&self, db: &Connection) -> Result<Vec<Item>> {
        let Some(folders) = &self.folders else {
            let mut items = spaces(db, &self.access)?;
            let seen = items.iter().map(|item| self.may_see(db, item)).collect::<Result<Vec<_>>>()?;
            let mut seen = seen.into_iter();
            items.retain(|_| seen.next().unwrap());
            return Ok(items);
        };
        let mut items = vec![];
        for id in folders {
            match self.item(db, id) {
                Ok(item) => items.push(item),
                // Deleted, moved away or no longer shared.
                Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        items.sort_by_cached_key(|item| name_key(&item.name));
        Ok(items)
    }

    /// A page of what is in a folder.
    pub fn children(&self, db: &Connection, id: &str, after: Option<&str>, limit: usize) -> Result<Page> {
        self.item(db, id)?;
        let page = children(db, &self.access, id, after, limit)?;
        let mut items = vec![];
        for item in page.items {
            if self.may_see(db, &item)? {
                items.push(item);
            }
        }
        Ok(Page { items, next: page.next })
    }

    /// Where something is, from what the agent has at the top down to itself.
    pub fn path(&self, db: &Connection, id: &str) -> Result<Vec<String>> {
        let steps = path(db, &self.access, id)?;
        let first = self.folders.as_ref().and_then(|folders| steps.iter().position(|step| folders.contains(&step.id)));
        Ok(steps.into_iter().skip(first.unwrap_or(0)).map(|step| step.name).collect())
    }

    /// The first `limit` of what `ask` finds that the agent may see, and
    /// whether there may be more.
    fn first(
        &self, db: &Connection, limit: usize, mut ask: impl FnMut(usize) -> Result<Vec<Found>>,
    ) -> Result<(Vec<Found>, bool)> {
        let mut most = limit + 1;
        loop {
            let found = ask(most)?;
            let is_all = found.len() < most;
            let mut seen = vec![];
            for one in found {
                if seen.len() <= limit && self.may_see(db, &one.item)? {
                    seen.push(one);
                }
            }
            if is_all || seen.len() > limit || most >= FAR {
                let more = seen.len() > limit || !is_all;
                seen.truncate(limit);
                return Ok((seen, more));
            }
            most = (most * 8).min(FAR);
        }
    }

    /// By name, as `model::search`.
    pub fn named(&self, db: &Connection, text: &str, limit: usize) -> Result<(Vec<Found>, bool)> {
        self.first(db, limit, |most| search(db, &self.access, text, most))
    }

    /// By what they say, as `texts::search`: on the connection of `Words`.
    pub fn saying(&self, db: &Connection, wanted: &Wanted, limit: usize) -> Result<(Vec<Found>, bool)> {
        self.first(db, limit, |most| texts::search(db, &self.access, wanted, most))
    }

    /// A file or package itself, as `model::contents` of its latest version.
    pub fn contents(&self, db: &Connection, id: &str) -> Result<(Item, String, u64)> {
        self.item(db, id)?;
        contents(db, &self.access, id, None)
    }

    /// Where to read what a file says. What it returns is read afterwards, so
    /// ask again before the agent gets any of it.
    pub fn text(&self, db: &Connection, id: &str) -> Result<(Item, Text)> {
        let item = self.item(db, id)?;
        let why = match item.kind {
            Kind::File => None,
            Kind::Space | Kind::Folder => Some("This is a folder. List it instead."),
            Kind::Link => Some("This is a symbolic link, which only names another place."),
            Kind::Package => Some("This is a document made of several files, such as from Pages or Keynote. Its text can’t be read here."),
        };
        if let Some(why) = why {
            return Ok((item, Text::None(why)));
        }
        let query = "SELECT v.object, t.object FROM nodes n JOIN versions v ON v.id = n.version LEFT JOIN texts t ON t.contents = v.object WHERE n.id = ?1";
        let (contents, taken): (String, Option<String>) = db.prepare_cached(query)?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let name = name_key(&item.name);
        let is_one_of = |endings: &[&str]| endings.iter().any(|ending| name.ends_with(ending));
        let text = match taken {
            Some(text) => Text::Taken(text),
            None if item.size == 0 => Text::None("This file is empty."),
            None if is_one_of(PLAIN) => Text::Plain(contents),
            None if is_one_of(DOCUMENTS) => Text::None(
                "The text of this document hasn’t been taken out. That takes a moment after it was saved. If it stays like this, the document is too large or damaged.",
            ),
            None => Text::Perhaps(contents),
        };
        Ok((item, text))
    }
}

/// What tells an agent of an item.
pub fn told(item: &Item, path: &[String]) -> serde_json::Value {
    let day = |ms: i64| jiff::Timestamp::from_millisecond(ms).map(|at| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()).ok();
    let mut told = json!({ "id": item.id, "name": item.name, "kind": item.kind, "path": path.join("/"), "modified": day(item.modified) });
    if !item.kind.is_folder() {
        told["size"] = json!(item.size);
    }
    told
}

#[cfg(test)]
mod tests {
    use super::{super::tests::*, *};

    fn rules_with(spaces: &[&str]) -> Rules {
        Rules { on: true, spaces: spaces.iter().map(|id| id.to_string()).collect(), ..Rules::default() }
    }

    fn reach(w: &World, user: &User, rules: &Rules, folders: &[&str]) -> Reach {
        let folders = (!folders.is_empty()).then(|| folders.iter().map(|id| id.to_string()).collect());
        w.db.run_blocking(|db| Reach::of(db, user, rules, folders, Origin::default())).unwrap()
    }

    fn names(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.name.as_str()).collect()
    }

    #[test]
    fn a_shared_space_is_closed_until_someone_opens_it() {
        let w = World::new();
        let shared = w.team.clone();
        let file = w.file(&shared, "plan.txt");
        let run = |rules: &Rules| {
            let reach = reach(&w, &w.ann, rules, &[]);
            w.db.run_blocking(|db| {
                let top = reach.top(db)?.iter().any(|item| item.id == shared);
                let found = reach.named(db, "plan", 10)?.0.len();
                Ok((top, found, reach.item(db, &file.id).is_ok(), reach.text(db, &file.id).is_ok()))
            })
            .unwrap()
        };
        assert_eq!(run(&rules_with(&[])), (false, 0, false, false));
        assert_eq!(run(&rules_with(&[&shared])), (true, 1, true, true));
    }

    #[test]
    fn only_the_picked_folders_are_there() {
        let w = World::new();
        let (a, b) = (w.folder(&w.own, "A"), w.folder(&w.own, "B"));
        let inner = w.folder(&a.id, "Inner");
        let (inside, outside) = (w.file(&inner.id, "report in.txt"), w.file(&b.id, "report out.txt"));
        let reach = reach(&w, &w.ann, &rules_with(&[]), &[&a.id]);
        w.db.run_blocking(|db| {
            assert_eq!(names(&reach.top(db)?), ["A"]);
            assert_eq!(names(&reach.children(db, &a.id, None, 10)?.items), ["Inner"]);
            assert_eq!(reach.path(db, &inside.id)?, ["A", "Inner", "report in.txt"]);
            for id in [&b.id, &outside.id, &w.own] {
                assert!(matches!(reach.item(db, id), Err(Error::NotFound)));
                assert!(matches!(reach.children(db, id, None, 10), Err(Error::NotFound)));
                assert!(matches!(reach.text(db, id), Err(Error::NotFound)));
            }
            let (found, more) = reach.named(db, "report", 10)?;
            assert_eq!((found.len(), found[0].item.id.as_str(), more), (1, inside.id.as_str(), false));
            Ok(())
        })
        .unwrap();
        // Out of the folder is out of sight, at once.
        w.ann(|db, a| update(db, a, &inside.id, &into(&b.id))).unwrap();
        assert!(w.db.run_blocking(|db| reach.item(db, &inside.id)).is_err());
        w.ann(|db, a| update(db, a, &outside.id, &into(&inner.id))).unwrap();
        assert!(w.db.run_blocking(|db| reach.item(db, &outside.id)).is_ok());
    }

    #[test]
    fn a_barred_label_keeps_things_from_agents() {
        let w = World::new();
        let folder = w.folder(&w.own, "Drawings");
        let (inside, other, open) = (w.file(&folder.id, "report in.txt"), w.file(&folder.id, "report itar.txt"), w.file(&w.own, "report open.txt"));
        w.db.run_blocking(|db| labels::set_list(db, &By::default(), &["CUI".into(), "ITAR".into()])).unwrap();
        w.ann(|db, a| labels::set(db, a, &other.id, Some("ITAR"))).unwrap();
        w.ann(|db, a| labels::set(db, a, &folder.id, Some("CUI"))).unwrap();
        let seen = |barred: &[&str], picked: &[&str]| {
            let rules = Rules { barred: barred.iter().map(|label| label.to_string()).collect(), ..rules_with(&[]) };
            let reach = reach(&w, &w.ann, &rules, picked);
            w.db.run_blocking(|db| {
                let found: BTreeSet<String> = reach.named(db, "report", 10)?.0.into_iter().map(|one| one.item.id).collect();
                for file in [&inside, &other, &open] {
                    let is_there = found.contains(&file.id);
                    assert_eq!((reach.item(db, &file.id).is_ok(), reach.text(db, &file.id).is_ok(), reach.contents(db, &file.id).is_ok()), (is_there, is_there, is_there));
                }
                assert_eq!(reach.children(db, &folder.id, None, 10).is_ok(), reach.item(db, &folder.id).is_ok());
                Ok((found.len(), reach.item(db, &folder.id).is_ok(), reach.top(db)?.len()))
            })
            .unwrap()
        };
        assert_eq!(seen(&[], &[]), (3, true, 1), "a label by itself bars nothing");
        assert_eq!(seen(&["ITAR"], &[]), (2, true, 1));
        // What is in the folder with another label of its own isn't an exception.
        assert_eq!(seen(&["CUI"], &[]), (1, false, 1));
        assert_eq!(seen(&["cui"], &[&folder.id]), (0, false, 0));
    }

    #[test]
    fn the_trash_is_not_there() {
        let w = World::new();
        let folder = w.folder(&w.own, "Old");
        let file = w.file(&folder.id, "secret.txt");
        w.ann(|db, a| update(db, a, &folder.id, &trashed(true))).unwrap();
        for picked in [&[][..], &[folder.id.as_str()][..]] {
            let reach = reach(&w, &w.ann, &rules_with(&[]), picked);
            w.db.run_blocking(|db| {
                assert!(reach.item(db, &folder.id).is_err() && reach.item(db, &file.id).is_err() && reach.text(db, &file.id).is_err());
                assert!(!names(&reach.top(db)?).contains(&"Old"));
                Ok(())
            })
            .unwrap();
        }
    }

    #[test]
    fn a_search_goes_on_past_what_is_out_of_reach() {
        let w = World::new();
        let (a, b) = (w.folder(&w.own, "A"), w.folder(&w.own, "B"));
        let mine = w.file(&a.id, "note mine.txt");
        for n in 0..40 {
            w.file(&b.id, &format!("note {n}.txt"));
        }
        let reach = reach(&w, &w.ann, &rules_with(&[]), &[&a.id]);
        let (found, more) = w.db.run_blocking(|db| reach.named(db, "note", 2)).unwrap();
        assert_eq!((found.len(), found[0].item.id.as_str(), more), (1, mine.id.as_str(), false));
    }

    #[test]
    fn what_loosens_the_rules() {
        let (off, on) = (Rules::default(), rules_with(&["a"]));
        assert!(on.loosen(&off) && !off.loosen(&on) && !on.loosen(&on));
        assert!(rules_with(&["a", "b"]).loosen(&on) && !rules_with(&[]).loosen(&on));
        let fewer = Rules { without: ["search".to_owned()].into(), ..on.clone() };
        assert!(on.loosen(&fewer) && !fewer.loosen(&on));
        let barred = Rules { barred: ["CUI".to_owned()].into(), ..on.clone() };
        assert!(on.loosen(&barred) && !barred.loosen(&on));
        let other = Client { id: "x".into(), name: "X".into(), redirects: vec!["https://x.example/back".into()] };
        assert!(Rules { clients: vec![other], ..on.clone() }.loosen(&on));
        assert!(!Rules { clients: vec![], ..on.clone() }.loosen(&on));
    }
}
