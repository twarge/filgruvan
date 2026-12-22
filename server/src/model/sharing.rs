//! Who a folder is shared with, and the groups made here.
//!
//! These functions check nothing by themselves unless they take an `Access`.
//! The others are for administrators, whom `api::admin` lets in.

use super::*;

/// Someone, or a group, that something can be shared with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    /// `user`, `group` for one from Pocket ID, or `local` for one made here.
    pub kind: String,
    /// The id of a person or a group made here; the name of one from Pocket ID.
    pub principal: String,
}

#[derive(Debug, Serialize)]
pub struct Grant {
    #[serde(flatten)]
    pub to: Principal,
    pub name: String,
    pub role: Role,
    pub since: i64,
    pub by: Option<String>,
}

/// Whose a space is: a person's, or a shared space.
#[derive(Debug, Serialize)]
pub struct Home {
    /// None for a shared space.
    pub owner: Option<String>,
    pub name: String,
}

pub fn home(db: &Connection, space: &str) -> Result<Home> {
    let query = "SELECT s.owner, coalesce(u.name, n.name) FROM spaces s JOIN nodes n ON n.id = s.id
                 LEFT JOIN users u ON u.id = s.owner WHERE s.id = ?1";
    Ok(db.prepare_cached(query)?.query_row([space], |r| Ok(Home { owner: r.get(0)?, name: r.get(1)? }))?)
}

#[derive(Debug, Serialize)]
pub struct Sharing {
    pub can_share: bool,
    pub home: Home,
    /// All that it is shared with, or only this person if they can't share it.
    pub grants: Vec<Grant>,
    /// Who else sees it, because of a folder it is in.
    pub inherited: Vec<Inherited>,
}

#[derive(Debug, Serialize)]
pub struct Inherited {
    /// The name of that folder.
    pub through: String,
    #[serde(flatten)]
    pub grant: Grant,
}

pub fn grants(db: &Connection, folder: &str) -> Result<Vec<Grant>> {
    let mut query = db.prepare_cached(
        "SELECT g.kind, g.principal, coalesce(u.name, t.name, g.principal), g.role = 'editor', g.created_at, b.name
         FROM grants g LEFT JOIN users u ON g.kind = 'user' AND u.id = g.principal
         LEFT JOIN teams t ON g.kind = 'local' AND t.id = g.principal LEFT JOIN users b ON b.id = g.created_by
         WHERE g.folder = ?1 ORDER BY g.kind = 'user', 3 COLLATE NOCASE",
    )?;
    let rows = query.query_map([folder], |r| {
        Ok(Grant {
            to: Principal { kind: r.get(0)?, principal: r.get(1)? },
            name: r.get(2)?,
            role: if r.get(3)? { Role::Editor } else { Role::Viewer },
            since: r.get(4)?,
            by: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Who has access to a folder, for someone who can see it.
pub fn sharing(db: &Connection, access: &Access, id: &str) -> Result<Sharing> {
    let folder = item(db, access, id)?;
    if !folder.kind.is_folder() || folder.within.is_none() {
        return Err(Error::Invalid(ONLY_FOLDERS.into()));
    }
    let (mut grants, mut inherited) = (grants(db, id)?, vec![]);
    if folder.can_share {
        let line = line_of(db, id)?;
        for step in line.iter().rev().skip(1).filter(|step| step.id == step.zone) {
            let through = self::grants(db, &step.id)?.into_iter();
            inherited.extend(through.map(|grant| Inherited { through: step.name.clone(), grant }));
        }
    } else {
        grants.retain(|grant| grant.to.kind == "user" && grant.to.principal == access.user.id);
    }
    Ok(Sharing { can_share: folder.can_share, home: home(db, &folder.home)?, grants, inherited })
}

const UNKNOWN: &str = "That person or group isn’t known here.";
const ONLY_FOLDERS: &str = "Only a folder can be shared.";

/// Shares a folder, changes a role, or with no role ends it. Says what for
/// the activity list.
pub fn share(db: &Connection, access: &Access, id: &str, to: &Principal, role: Option<Role>) -> Result<String> {
    let folder = item(db, access, id)?;
    if !folder.kind.is_folder() || folder.within.is_none() {
        return Err(Error::Invalid(ONLY_FOLDERS.into()));
    }
    // Anyone may leave.
    let leaving = role.is_none() && to.kind == "user" && to.principal == access.user.id;
    if !folder.can_share && !leaving {
        return Err(Error::Forbidden("Only those who can change the space this folder is in can share it."));
    }
    let Some(role) = role else { return end(db, id, to) };
    if is_gone(db, id)? {
        return Err(Error::NotFound);
    }
    if to.kind == "user" && home(db, &folder.home)?.owner.as_ref() == Some(&to.principal) {
        return Err(Error::Invalid("It is already theirs.".into()));
    }
    if to.kind == "group" && !provider_groups(db)?.contains(&to.principal) {
        return Err(Error::Invalid(UNKNOWN.into()));
    }
    grant(db, id, to, role, &access.user.id)?;
    describe(db, id, to, Some(role))
}

/// “Plans: Bob Lind (editor)”.
fn describe(db: &Connection, folder: &str, to: &Principal, role: Option<Role>) -> Result<String> {
    let folder: String = db.query_row("SELECT name FROM nodes WHERE id = ?1", [folder], |r| r.get(0))?;
    let role = role.map_or(String::new(), |role| format!(" ({role:?})").to_lowercase());
    Ok(format!("{folder}: {}{role}", name(db, to)?))
}

fn name(db: &Connection, of: &Principal) -> Result<String> {
    let query = match of.kind.as_str() {
        "user" => "SELECT name FROM users WHERE id = ?1",
        "local" => "SELECT name FROM teams WHERE id = ?1",
        _ => return Ok(of.principal.clone()),
    };
    Ok(db.query_row(query, [&of.principal], |r| r.get(0)).optional()?.unwrap_or_else(|| "someone".into()))
}

/// For a folder or a space. Whether the one who asks may do this has been checked.
pub fn grant(db: &Connection, folder: &str, to: &Principal, role: Role, by: &str) -> Result<()> {
    let known = match to.kind.as_str() {
        "user" => db.query_row("SELECT EXISTS (SELECT 1 FROM users WHERE id = ?1)", [&to.principal], |r| r.get(0))?,
        "local" => db.query_row("SELECT EXISTS (SELECT 1 FROM teams WHERE id = ?1)", [&to.principal], |r| r.get(0))?,
        "group" => !to.principal.trim().is_empty(),
        _ => false,
    };
    if !known {
        return Err(Error::Invalid(UNKNOWN.into()));
    }
    let zone: String = db.query_row("SELECT zone FROM nodes WHERE id = ?1", [folder], |r| r.get(0))?;
    db.execute(
        "INSERT INTO grants VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (folder, kind, principal) DO UPDATE SET role = excluded.role",
        (folder, &to.kind, &to.principal, in_db(role), now(), by),
    )?;
    if zone != folder {
        // It becomes a zone of its own, but for what is in the trash there: that
        // was thrown away before anyone new could see it.
        let mut query = db.prepare_cached(
            "WITH RECURSIVE down(id) AS (
                 SELECT ?1 UNION ALL SELECT n.id FROM nodes n JOIN down ON n.parent = down.id WHERE n.trashed_at IS NULL)
             SELECT n.id, n.zone FROM down CROSS JOIN nodes n ON n.id = down.id WHERE n.zone = ?2",
        )?;
        let nodes = query.query_map((folder, zone), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        change_zone(db, nodes, folder)?;
    }
    // What someone sees may have changed without any item changing.
    next_seq(db)?;
    Ok(())
}

fn in_db(role: Role) -> &'static str {
    if role == Role::Editor { "editor" } else { "viewer" }
}

/// Ends one share of a folder or a space. Says what for the activity list.
pub fn end(db: &Connection, folder: &str, to: &Principal) -> Result<String> {
    let what = describe(db, folder, to, None)?;
    let gone = db.execute(
        "DELETE FROM grants WHERE folder = ?1 AND kind = ?2 AND principal = ?3",
        (folder, &to.kind, &to.principal),
    )?;
    if gone == 0 {
        return Err(Error::NotFound);
    }
    settle(db, folder)?;
    Ok(what)
}

/// A folder that is shared with nobody any more is no zone of its own.
fn settle(db: &Connection, folder: &str) -> Result<()> {
    next_seq(db)?;
    let query = "SELECT up.zone FROM nodes n JOIN nodes up ON up.id = n.parent
                 WHERE n.id = ?1 AND NOT EXISTS (SELECT 1 FROM grants WHERE folder = ?1)";
    let around: Option<String> = db.query_row(query, [folder], |r| r.get(0)).optional()?;
    if let Some(around) = around {
        let mut query = db.prepare_cached(&format!(
            "{SUBTREE} SELECT n.id, n.zone FROM down CROSS JOIN nodes n ON n.id = down.id WHERE n.zone = ?1"
        ))?;
        let nodes = query.query_map([folder], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        change_zone(db, nodes, &around)?;
    }
    Ok(())
}

/// Ends all that is shared with a person or group that is to go.
pub fn end_all(db: &Connection, to: &Principal) -> Result<()> {
    let mut query = db.prepare("DELETE FROM grants WHERE kind = ?1 AND principal = ?2 RETURNING folder")?;
    let folders = query.query_map((&to.kind, &to.principal), |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    folders.iter().try_for_each(|folder| settle(db, folder))
}

#[derive(Debug, Serialize)]
pub struct Share {
    pub folder: String,
    pub folder_name: String,
    pub home: Home,
    #[serde(flatten)]
    pub grant: Grant,
}

/// Every folder that is shared, for administrators. Spaces aren't in it.
pub fn all(db: &Connection) -> Result<Vec<Share>> {
    let mut query = db.prepare(
        "SELECT id, name, space FROM nodes WHERE parent IS NOT NULL AND id IN (SELECT folder FROM grants)
         ORDER BY name_key, id",
    )?;
    let folders = query.query_map((), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let mut shares = vec![];
    for row in folders {
        let (folder, name, space): (String, String, String) = row?;
        for grant in grants(db, &folder)? {
            shares.push(Share { folder: folder.clone(), folder_name: name.clone(), home: home(db, &space)?, grant });
        }
    }
    Ok(shares)
}

// MARK: - People and groups

/// Someone to choose when sharing.
#[derive(Debug, Serialize)]
pub struct Candidate {
    #[serde(flatten)]
    pub to: Principal,
    pub name: String,
    /// The email address of a person.
    pub detail: String,
}

/// The groups that people here have from Pocket ID.
pub fn provider_groups(db: &Connection) -> Result<Vec<String>> {
    let mut query = db.prepare_cached("SELECT DISTINCT value FROM users, json_each(users.groups) ORDER BY value")?;
    Ok(query.query_map((), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// People and groups with all of these words in their name or address.
pub fn candidates(db: &Connection, text: &str, limit: usize) -> Result<Vec<Candidate>> {
    let words: Vec<String> = text.split_whitespace().map(name_key).collect();
    let to = |kind: &str, principal: String| Principal { kind: kind.into(), principal };
    let mut query = db.prepare_cached("SELECT id, name, email FROM users ORDER BY name COLLATE NOCASE")?;
    let people = query.query_map((), |r| Ok(Candidate { to: to("user", r.get(0)?), name: r.get(1)?, detail: r.get(2)? }))?;
    let mut all = people.collect::<rusqlite::Result<Vec<_>>>()?;
    let teams = teams(db)?.into_iter().map(|team| (to("local", team.id), team.name));
    let groups = provider_groups(db)?.into_iter().map(|name| (to("group", name.clone()), name));
    all.extend(teams.chain(groups).map(|(to, name)| Candidate { to, name, detail: String::new() }));
    all.retain(|c| {
        let text = name_key(&format!("{} {}", c.name, c.detail));
        words.iter().all(|word| text.contains(word))
    });
    all.truncate(limit);
    Ok(all)
}

/// A group made here.
#[derive(Debug, Serialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    /// Users' ids.
    pub members: Vec<String>,
}

pub fn teams(db: &Connection) -> Result<Vec<Team>> {
    let mut query = db.prepare_cached(
        "SELECT t.id, t.name, (SELECT json_group_array(user) FROM team_members WHERE team = t.id) FROM teams t
         ORDER BY t.name_key",
    )?;
    let rows = query.query_map((), |r| {
        let members: String = r.get(2)?;
        Ok(Team { id: r.get(0)?, name: r.get(1)?, members: serde_json::from_str(&members).unwrap_or_default() })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Makes a group, or with an `id` changes one. Its members are users' ids.
pub fn save_team(db: &Connection, id: Option<&str>, name: &str, members: &[String]) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || length(name) > LONGEST_NAME {
        return Err(Error::Invalid("That name can’t be used.".into()));
    }
    // Two of the same name would make it unclear whom something is shared with.
    let key = name_key(name);
    let other = db.query_row("SELECT id FROM teams WHERE name_key = ?1", [&key], |r| r.get::<_, String>(0)).optional()?;
    if other.is_some_and(|other| Some(&*other) != id) || provider_groups(db)?.iter().any(|group| name_key(group) == key) {
        return Err(Error::Invalid("There already is a group of that name.".into()));
    }
    let id = match id {
        Some(id) => {
            if db.execute("UPDATE teams SET name = ?2, name_key = ?3 WHERE id = ?1", (id, name, key))? == 0 {
                return Err(Error::NotFound);
            }
            id.to_owned()
        }
        None => {
            let id = new_id();
            db.execute("INSERT INTO teams VALUES (?1, ?2, ?3, ?4)", (&id, name, key, now()))?;
            id
        }
    };
    db.execute("DELETE FROM team_members WHERE team = ?1", [&id])?;
    for user in members.iter().collect::<BTreeSet<_>>() {
        if db.execute("INSERT INTO team_members SELECT ?1, id FROM users WHERE id = ?2", (&id, user))? == 0 {
            return Err(Error::Invalid(UNKNOWN.into()));
        }
    }
    next_seq(db)?;
    Ok(id)
}

/// Deletes a group and all that is shared with it. Returns its name.
pub fn delete_team(db: &Connection, id: &str) -> Result<String> {
    end_all(db, &Principal { kind: "local".into(), principal: id.into() })?;
    Ok(db.query_row("DELETE FROM teams WHERE id = ?1 RETURNING name", [id], |r| r.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{World, at, follow, into, over, trashed};
    use super::*;

    fn to(kind: &str, principal: &str) -> Principal {
        Principal { kind: kind.into(), principal: principal.into() }
    }

    fn named(name: &str) -> Patch {
        Patch { name: Some(name.into()), ..Patch::default() }
    }

    impl World {
        /// Ann's.
        fn share(&self, folder: &Item, with: &str, role: Role) {
            self.ann(|db, a| share(db, a, &folder.id, &to("user", with), Some(role))).unwrap();
        }

        fn unshare(&self, folder: &Item, with: &str) {
            self.ann(|db, a| share(db, a, &folder.id, &to("user", with), None)).unwrap();
        }

        /// Someone in no group, with an own space.
        fn eve(&self) -> User {
            self.db
                .run_blocking(|tx| {
                    tx.execute("INSERT INTO users VALUES ('eve', 'eve', 'Eve', '', '[]', 0, 0, 0)", ())?;
                    create_space(tx, "Eve", Some("eve"), None)
                })
                .unwrap();
            User { id: "eve".into(), name: "Eve".into(), groups: vec![], ..self.ann.clone() }
        }

        fn seen(&self, user: &User, id: &str) -> Result<Item> {
            self.as_user(user, |db, a| item(db, a, id))
        }

        fn changed(&self, user: &User, item: &Item, patch: Patch) -> Result<Item> {
            self.as_user(user, |db, a| update(db, a, &item.id, &patch))
        }

        fn top(&self, user: &User) -> Vec<String> {
            self.as_user(user, spaces).unwrap().into_iter().map(|i| i.name).collect()
        }

        /// Whether each item has the zone of its place.
        fn check_zones(&self) {
            let wrong = "SELECT count(*) FROM nodes n LEFT JOIN nodes up ON up.id = n.parent WHERE n.trashed_at IS NULL
                AND n.zone != iif(n.id IN (SELECT folder FROM grants) OR up.id IS NULL, n.id, up.zone)";
            let far = "SELECT count(*) FROM nodes n JOIN nodes up ON up.id = n.parent WHERE n.space != up.space";
            for query in [wrong, far] {
                assert_eq!(self.db.run_blocking(|tx| Ok(tx.query_row(query, (), |r| r.get::<_, i64>(0))?)).unwrap(), 0);
            }
        }
    }

    fn not_found<T>(result: Result<T>) -> bool {
        matches!(result, Err(Error::NotFound))
    }

    fn forbidden<T>(result: Result<T>) -> bool {
        matches!(result, Err(Error::Forbidden(_)))
    }

    #[test]
    fn a_shared_folder_shows_alone_and_at_the_top() {
        let w = World::new();
        let outer = w.folder(&w.own, "Private");
        let plans = w.folder(&outer.id, "Plans");
        let (inside, beside) = (w.file(&plans.id, "in"), w.file(&outer.id, "beside"));
        w.share(&plans, "bob", Role::Viewer);
        w.check_zones();
        let seen = w.seen(&w.bob, &plans.id).unwrap();
        assert_eq!((seen.kind, seen.parent, seen.role), (Kind::Space, None, Role::Viewer));
        assert!(seen.is_share && seen.fixed && seen.shared && !seen.can_share);
        assert_eq!(w.top(&w.bob), ["Bob", "Team", "Plans"]);
        assert_eq!(w.seen(&w.bob, &inside.id).unwrap().space, plans.id);
        for hidden in [&w.own, &outer.id, &beside.id] {
            assert!(not_found(w.seen(&w.bob, hidden)));
        }
        // Nothing above it is named.
        let names = |path: Vec<Step>| path.into_iter().map(|step| step.name).collect::<Vec<_>>();
        assert_eq!(names(w.bob(|db, a| path(db, a, &inside.id)).unwrap()), ["Plans", "in"]);
        let found = w.bob(|db, a| search(db, a, "plans", 9)).unwrap();
        assert_eq!((found.len(), names(found.into_iter().next().unwrap().path)), (1, vec!["Plans".to_owned()]));
        assert!(w.bob(|db, a| search(db, a, "beside", 9)).unwrap().is_empty());
        // For Ann it stays where it is.
        let hers = w.seen(&w.ann, &plans.id).unwrap();
        assert_eq!((hers.kind, hers.parent.as_ref()), (Kind::Folder, Some(&outer.id)));
        assert!(hers.is_share && !hers.fixed && hers.can_share);
        assert_eq!(w.top(&w.ann), ["Ann", "Team"]);
    }

    #[test]
    fn a_viewer_changes_nothing_and_an_editor_only_what_is_inside() {
        let w = World::new();
        let plans = w.folder(&w.own, "Plans");
        let file = w.file(&plans.id, "f");
        w.share(&plans, "bob", Role::Viewer);
        assert!(forbidden(w.changed(&w.bob, &file, trashed(true))) && forbidden(w.changed(&w.bob, &plans, named("x"))));
        assert!(forbidden(w.put(&w.bob, 1, at(&plans.id, "x"))) && forbidden(w.put(&w.bob, 1, over(&file, file.content_rev))));
        assert!(forbidden(w.bob(|db, a| delete(db, a, &file.id, None, None, false))));
        w.share(&plans, "bob", Role::Editor);
        let made = w.put(&w.bob, 100, at(&plans.id, "x")).unwrap().item;
        assert_eq!(w.db.run_blocking(|tx| usage(tx, &w.own)).unwrap(), 110, "counts for Ann");
        assert!(not_found(w.changed(&w.bob, &made, into(&w.own))));
        // Not the folder itself, but for its name.
        for patch in [trashed(true), trashed(false), into(&w.team)] {
            assert!(forbidden(w.changed(&w.bob, &plans, patch)));
        }
        assert!(forbidden(w.bob(|db, a| delete(db, a, &plans.id, None, None, false))));
        assert_eq!(w.changed(&w.bob, &plans, named("Budget")).unwrap().name, "Budget");
        assert_eq!(w.names(&w.own), ["Budget"]);
        // Nor may he pass it on, or anything in it.
        let inner = w.as_user(&w.bob, |db, a| create_folder(db, a, &plans.id, "inner", &Details::default())).unwrap();
        for folder in [&plans, &inner] {
            assert!(!w.seen(&w.bob, &folder.id).unwrap().can_share);
            assert!(forbidden(w.bob(|db, a| share(db, a, &folder.id, &to("group", "team"), Some(Role::Viewer)))));
        }
        assert!(forbidden(w.bob(|db, a| share(db, a, &plans.id, &to("user", "ann"), None))));
        w.check_zones();
    }

    #[test]
    fn several_ways_in_add_up() {
        let w = World::new();
        let eve = w.eve();
        let (outer, plans) = (w.folder(&w.own, "Outer"), w.folder(&w.own, "Plans"));
        let plans = w.changed(&w.ann, &plans, into(&outer.id)).unwrap();
        let file = w.file(&plans.id, "f");
        let role = |user: &User| w.seen(user, &file.id).map(|item| item.role).ok();
        w.share(&plans, "bob", Role::Editor);
        w.share(&outer, "bob", Role::Viewer);
        w.share(&outer, "eve", Role::Viewer);
        assert_eq!((role(&w.bob), role(&eve)), (Some(Role::Editor), Some(Role::Viewer)));
        // Bob finds it in its place, once. He can't take it from there.
        assert_eq!(w.top(&w.bob), ["Bob", "Team", "Outer"]);
        let seen = w.seen(&w.bob, &plans.id).unwrap();
        assert_eq!((seen.parent.as_ref(), seen.kind, seen.fixed), (Some(&outer.id), Kind::Folder, true));
        assert!(forbidden(w.changed(&w.bob, &plans, trashed(true))));
        // One share further down can't take away.
        w.share(&outer, "bob", Role::Editor);
        w.share(&plans, "bob", Role::Viewer);
        assert_eq!(role(&w.bob), Some(Role::Editor));
        w.unshare(&outer, "bob");
        assert_eq!(role(&w.bob), Some(Role::Viewer));
        assert_eq!(w.top(&w.bob), ["Bob", "Team", "Plans"]);
        // Ending what is outside leaves what is inside.
        w.unshare(&outer, "eve");
        w.check_zones();
        assert_eq!((role(&w.bob), role(&eve)), (Some(Role::Viewer), None));
        // A group, and a person in it.
        w.ann(|db, a| share(db, a, &plans.id, &to("group", "team"), Some(Role::Editor))).unwrap();
        assert_eq!(role(&w.bob), Some(Role::Editor));
        w.unshare(&plans, "bob");
        assert_eq!(role(&w.bob), Some(Role::Editor));
        w.ann(|db, a| share(db, a, &plans.id, &to("group", "team"), None)).unwrap();
        assert_eq!(role(&w.bob), None);
        w.check_zones();
        let all = "SELECT count(*) FROM nodes WHERE zone != space";
        assert_eq!(w.db.run_blocking(|tx| Ok(tx.query_row(all, (), |r| r.get::<_, i64>(0))?)).unwrap(), 0);
    }

    #[test]
    fn a_name_that_is_taken_stays_apart() {
        let w = World::new();
        let (one, two) = (w.folder(&w.own, "a"), w.folder(&w.own, "b"));
        let (plans, more) = (w.folder(&one.id, "Team"), w.folder(&two.id, "TEAM"));
        w.share(&plans, "bob", Role::Editor);
        std::thread::sleep(std::time::Duration::from_millis(2));
        w.share(&more, "bob", Role::Editor);
        assert_eq!(w.top(&w.bob), ["Bob", "Team", "TEAM (Ann 2)", "Team (Ann)"]);
        // Saying what he sees is no new name.
        assert_eq!(w.changed(&w.bob, &plans, named("Team (Ann)")).unwrap().name, "Team (Ann)");
        assert_eq!(w.seen(&w.ann, &plans.id).unwrap().name, "Team");
        // Ann has “Other” there already, which Bob can't see and isn't told of.
        w.file(&one.id, "Other");
        assert_eq!(w.changed(&w.bob, &plans, named("other")).unwrap().name, "other 2");
        assert!(matches!(w.changed(&w.ann, &plans, named("other")), Err(Error::NameTaken(_))));
        // Now the other one's name is free, and his Mac hears of both.
        assert_eq!(w.top(&w.bob), ["Bob", "Team", "other 2", "TEAM (Ann)"]);
    }

    #[test]
    fn renames_keep_the_share_and_send_no_contents() {
        let w = World::new();
        let plans = w.folder(&w.own, "Plans");
        let file = w.file(&plans.id, "f");
        w.share(&plans, "bob", Role::Editor);
        let (for_ann, for_bob) = (w.ann(cursor).unwrap(), w.bob(cursor).unwrap());
        // Both at once: the last one counts. And a save meanwhile keeps its place.
        w.changed(&w.ann, &plans, named("Plans A")).unwrap();
        w.changed(&w.bob, &plans, named("Plans B")).unwrap();
        for (user, since) in [(&w.ann, for_ann), (&w.bob, for_bob)] {
            assert_eq!(follow(&w, user, since, 9), (vec![plans.id.clone()], vec![]));
            let now = w.seen(user, &plans.id).unwrap();
            assert_eq!((now.name.as_str(), now.content_rev), ("Plans B", plans.content_rev));
            assert_eq!(w.seen(user, &file.id).unwrap().content_rev, file.content_rev);
        }
        w.changed(&w.ann, &file, named("g")).unwrap();
        let saved = w.put(&w.bob, 20, over(&file, file.content_rev)).unwrap();
        assert!(saved.conflict_copy.is_none() && saved.item.name == "g");
    }

    #[test]
    fn a_mac_hears_what_comes_and_goes() {
        for limit in [1, 3, 100] {
            let w = World::new();
            let (outer, plans) = (w.folder(&w.own, "Outer"), w.folder(&w.own, "Plans"));
            w.changed(&w.ann, &plans, into(&outer.id)).unwrap();
            let inner = w.folder(&plans.id, "inner");
            let file = w.file(&inner.id, "f");
            let sorted = |mut list: Vec<String>| {
                list.sort();
                list
            };
            let all = sorted(vec![plans.id.clone(), inner.id.clone(), file.id.clone()]);
            let bob = |since: String| {
                let (changed, deleted) = follow(&w, &w.bob, since, limit);
                (changed, deleted)
            };
            let now = || (w.ann(cursor).unwrap(), w.bob(cursor).unwrap());
            // Shared: he gets the folder. For Ann, all of it is shared now.
            let (for_ann, for_bob) = now();
            w.share(&plans, "bob", Role::Editor);
            let (changed, deleted) = bob(for_bob.clone());
            assert!(changed.contains(&plans.id) && deleted.is_empty(), "{limit}: {changed:?} {deleted:?}");
            let (changed, deleted) = follow(&w, &w.ann, for_ann, limit);
            assert!(all.iter().all(|id| changed.contains(id)) && deleted.is_empty());
            // Shared again higher up: it moves there. Nothing goes.
            let (_, for_bob) = now();
            w.share(&outer, "bob", Role::Editor);
            let (changed, deleted) = bob(for_bob);
            assert!(deleted.is_empty() && changed.contains(&outer.id) && changed.contains(&plans.id));
            // And back: it stays, but not what it was in.
            let (_, for_bob) = now();
            w.unshare(&outer, "bob");
            assert_eq!(bob(for_bob), (vec![plans.id.clone()], vec![outer.id.clone()]));
            // Something above it goes to the trash, and comes back.
            let (_, for_bob) = now();
            w.changed(&w.ann, &outer, trashed(true)).unwrap();
            assert!(not_found(w.seen(&w.bob, &file.id)) && not_found(w.put(&w.bob, 1, over(&file, file.content_rev))));
            let (changed, deleted) = bob(for_bob);
            assert_eq!((changed, deleted.last(), sorted(deleted.clone())), (vec![], Some(&plans.id), all.clone()));
            let (_, for_bob) = now();
            w.changed(&w.ann, &outer, trashed(false)).unwrap();
            assert_eq!(bob(for_bob), (vec![plans.id.clone()], vec![]));
            // Into another space, in which he sees it anyway: it stays there.
            let (_, for_bob) = now();
            w.changed(&w.ann, &plans, into(&w.team)).unwrap();
            w.check_zones();
            let (changed, deleted) = bob(for_bob);
            assert!(changed.contains(&plans.id) && deleted.is_empty());
            assert_eq!(w.seen(&w.bob, &plans.id).unwrap().parent.as_ref(), Some(&w.team));
            w.changed(&w.ann, &plans, into(&outer.id)).unwrap();
            // Ended: all of it goes, the contents first.
            let (for_ann, for_bob) = now();
            w.unshare(&plans, "bob");
            let (changed, deleted) = bob(for_bob);
            assert_eq!((changed, deleted.last(), sorted(deleted.clone())), (vec![], Some(&plans.id), all.clone()));
            assert!(follow(&w, &w.ann, for_ann, limit).1.is_empty());
            assert!(not_found(w.seen(&w.bob, &file.id)));
            // Deleted for good while he has it.
            w.share(&plans, "bob", Role::Editor);
            let (_, for_bob) = now();
            w.changed(&w.ann, &plans, trashed(true)).unwrap();
            w.ann(|db, a| delete(db, a, &plans.id, None, None, true)).unwrap();
            let (changed, deleted) = bob(for_bob);
            assert_eq!((changed, sorted(deleted)), (vec![], all));
            assert!(w.db.run_blocking(|tx| super::all(tx)).unwrap().is_empty());
        }
    }

    #[test]
    fn moving_in_and_out_changes_who_sees_it() {
        let w = World::new();
        let eve = w.eve();
        let (plans, more, private) = (w.folder(&w.own, "Plans"), w.folder(&w.own, "More"), w.folder(&w.own, "Private"));
        w.share(&plans, "bob", Role::Editor);
        w.share(&more, "eve", Role::Viewer);
        let folder = w.folder(&private.id, "d");
        let (file, nested) = (w.file(&folder.id, "f"), w.folder(&folder.id, "nested"));
        let deep = w.file(&nested.id, "deep");
        w.share(&nested, "eve", Role::Viewer);
        let sees = |id: &str| (w.seen(&w.bob, id).is_ok(), w.seen(&eve, id).is_ok());
        assert_eq!((sees(&file.id), sees(&deep.id)), ((false, false), (false, true)));
        w.changed(&w.ann, &folder, into(&plans.id)).unwrap();
        w.check_zones();
        assert_eq!((sees(&file.id), sees(&deep.id)), ((true, false), (true, true)));
        // From one to another.
        let since = w.bob(cursor).unwrap();
        w.changed(&w.ann, &folder, into(&more.id)).unwrap();
        w.check_zones();
        assert_eq!((sees(&file.id), sees(&deep.id)), ((false, true), (false, true)));
        assert_eq!(follow(&w, &w.bob, since, 9).1.len(), 4);
        // Bob can take something of his own in, and out again.
        let mine = w.bob(|db, a| Ok(spaces(db, a)?.remove(0))).unwrap();
        let his = w.put(&w.bob, 5, at(&mine.id, "his")).unwrap().item;
        w.changed(&w.bob, &his, into(&plans.id)).unwrap();
        assert!(w.seen(&w.ann, &his.id).is_ok() && w.db.run_blocking(|tx| usage(tx, &mine.id)).unwrap() == 0);
        w.changed(&w.bob, &his, into(&mine.id)).unwrap();
        assert!(not_found(w.seen(&w.ann, &his.id)));
        w.check_zones();
        // A shared folder in another's share: it goes where they put it, and stays shared.
        let sub = w.folder(&plans.id, "sub");
        w.share(&sub, "eve", Role::Viewer);
        w.changed(&w.bob, &sub, into(&mine.id)).unwrap();
        w.check_zones();
        assert!(not_found(w.seen(&w.ann, &sub.id)) && w.seen(&eve, &sub.id).is_ok());
    }

    #[test]
    fn the_trash_of_a_shared_folder() {
        let w = World::new();
        let plans = w.folder(&w.own, "Plans");
        let (before, file) = (w.file(&plans.id, "before"), w.file(&plans.id, "f"));
        w.changed(&w.ann, &before, trashed(true)).unwrap();
        w.share(&plans, "bob", Role::Editor);
        // What was thrown away before is none of his business, until it is back.
        assert!(w.bob(all_trash).unwrap().is_empty() && not_found(w.seen(&w.bob, &before.id)));
        assert!(w.bob(|db, a| history::moments(db, a, &plans.id)).is_ok());
        w.changed(&w.ann, &before, trashed(false)).unwrap();
        w.check_zones();
        assert!(w.seen(&w.bob, &before.id).is_ok());
        w.changed(&w.bob, &file, trashed(true)).unwrap();
        assert_eq!(w.ann(all_trash).unwrap()[0].by.as_deref(), Some("Bob"));
        assert!(forbidden(w.ann(|db, a| delete(db, a, &file.id, None, None, true))));
        // Its folder is gone: it comes back to what is shared, not to where Bob can't see it.
        let inner = w.folder(&plans.id, "inner");
        let deep = w.file(&inner.id, "deep");
        w.changed(&w.ann, &deep, trashed(true)).unwrap();
        w.changed(&w.ann, &inner, trashed(true)).unwrap();
        assert_eq!(w.changed(&w.ann, &deep, trashed(false)).unwrap().parent.as_ref(), Some(&plans.id));
        // Ann's own folder with the shared one in it can't go at once, and what
        // Bob threw away stays in the trash when it does.
        let outer = w.folder(&w.own, "Outer");
        w.changed(&w.ann, &plans, into(&outer.id)).unwrap();
        assert!(forbidden(w.ann(|db, a| delete(db, a, &outer.id, None, None, true))));
        w.changed(&w.ann, &outer, trashed(true)).unwrap();
        w.ann(|db, a| delete(db, a, &outer.id, None, None, true)).unwrap();
        let left = w.ann(all_trash).unwrap();
        assert_eq!((left.len(), &left[0].item.id), (1, &file.id));
        assert!(not_found(w.seen(&w.bob, &file.id)));
        w.check_zones();
    }

    #[test]
    fn history_ends_where_the_share_does() {
        let w = World::new();
        let outer = w.folder(&w.own, "Outer");
        let plans = w.folder(&outer.id, "Plans");
        let (file, moved) = (w.file(&plans.id, "f"), w.file(&plans.id, "moved"));
        std::thread::sleep(std::time::Duration::from_millis(3));
        let then = now();
        std::thread::sleep(std::time::Duration::from_millis(3));
        w.changed(&w.ann, &moved, into(&w.own)).unwrap();
        w.put(&w.ann, 20, over(&file, file.content_rev)).unwrap();
        w.share(&plans, "bob", Role::Editor);
        let past = w.bob(|db, a| history::moment(db, a, &plans.id, then)).unwrap();
        assert_eq!(past.items.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["f"], "what is in it now");
        assert_eq!(past.path.iter().map(|step| step.name.as_str()).collect::<Vec<_>>(), ["Plans"]);
        w.bob(|db, a| history::restore(db, a, &w.bob, &plans.id, std::slice::from_ref(&file.id), then, 9)).unwrap();
        assert_eq!(w.seen(&w.ann, &file.id).unwrap().size, 10);
        assert!(not_found(w.bob(|db, a| history::moment(db, a, &outer.id, then))));
        assert_eq!(w.bob(|db, a| versions(db, a, &file.id)).unwrap().len(), 3);
    }

    #[test]
    fn only_folders_and_only_with_people_who_are_known() {
        let w = World::new();
        let (plans, file) = (w.folder(&w.own, "Plans"), w.file(&w.own, "f"));
        let try_with = |id: &str, with: Principal| w.ann(|db, a| share(db, a, id, &with, Some(Role::Viewer)));
        for id in [&file.id, &w.own, &w.team] {
            assert!(matches!(try_with(id, to("user", "bob")), Err(Error::Invalid(_))));
        }
        for with in [to("user", "zoe"), to("user", "ann"), to("group", "nobody"), to("local", "x"), to("all", "bob")] {
            assert!(matches!(try_with(&plans.id, with), Err(Error::Invalid(_))));
        }
        w.changed(&w.ann, &plans, trashed(true)).unwrap();
        assert!(try_with(&plans.id, to("user", "bob")).is_err());
        // In a shared space, those who may change things there can share.
        let theirs = w.folder(&w.team, "Theirs");
        w.eve();
        w.bob(|db, a| share(db, a, &theirs.id, &to("user", "eve"), Some(Role::Viewer))).unwrap();
        w.db.run_blocking(|tx| Ok(tx.execute("UPDATE grants SET role = 'viewer' WHERE kind = 'group'", ())?)).unwrap();
        assert!(forbidden(w.bob(|db, a| share(db, a, &theirs.id, &to("user", "eve"), Some(Role::Editor)))));
    }

    #[test]
    fn who_has_access_shows_to_those_who_may_share() {
        let w = World::new();
        let outer = w.folder(&w.own, "Outer");
        let plans = w.folder(&outer.id, "Plans");
        w.eve();
        w.share(&outer, "eve", Role::Viewer);
        w.share(&plans, "bob", Role::Editor);
        w.ann(|db, a| share(db, a, &plans.id, &to("group", "team"), Some(Role::Viewer))).unwrap();
        let hers = w.ann(|db, a| sharing(db, a, &plans.id)).unwrap();
        assert_eq!(hers.grants.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["team", "Bob"]);
        assert_eq!((hers.inherited.len(), hers.inherited[0].through.as_str()), (1, "Outer"));
        let his = w.bob(|db, a| sharing(db, a, &plans.id)).unwrap();
        assert_eq!((his.can_share, his.home.name.as_str(), his.grants.len(), his.inherited.len()), (false, "Ann", 1, 0));
        // He leaves, but still is in the group.
        w.bob(|db, a| share(db, a, &plans.id, &to("user", "bob"), None)).unwrap();
        assert_eq!(w.seen(&w.bob, &plans.id).unwrap().role, Role::Viewer);
        assert!(not_found(w.bob(|db, a| share(db, a, &plans.id, &to("user", "bob"), None))));
        assert!(not_found(w.bob(|db, a| sharing(db, a, &outer.id))));
    }

    #[test]
    fn groups_made_here() {
        let w = World::new();
        let eve = w.eve();
        let plans = w.folder(&w.own, "Plans");
        let save = |id: Option<&str>, name: &str, who: &[&str]| {
            let members: Vec<String> = who.iter().map(|who| who.to_string()).collect();
            w.db.run_blocking(|tx| save_team(tx, id, name, &members))
        };
        let id = save(None, "Family", &["eve", "eve"]).unwrap();
        for name in ["", "FAMILY", "Team"] {
            assert!(matches!(save(None, name, &[]), Err(Error::Invalid(_))), "{name}");
        }
        assert!(save(None, "Others", &["zoe"]).is_err());
        w.ann(|db, a| share(db, a, &plans.id, &to("local", &id), Some(Role::Viewer))).unwrap();
        assert!(w.seen(&eve, &plans.id).is_ok() && not_found(w.seen(&w.bob, &plans.id)));
        // Out of the group: her Mac hears it.
        let since = w.as_user(&eve, cursor).unwrap();
        save(Some(&id), "Kin", &["bob"]).unwrap();
        assert!(not_found(w.seen(&eve, &plans.id)) && w.seen(&w.bob, &plans.id).is_ok());
        assert_eq!(follow(&w, &eve, since, 9), (vec![], vec![plans.id.clone()]));
        assert_eq!(w.db.run_blocking(|tx| all(tx)).unwrap()[0].grant.name, "Kin");
        w.db.run_blocking(|tx| delete_team(tx, &id)).unwrap();
        assert!(not_found(w.seen(&w.bob, &plans.id)));
        w.check_zones();
        let names = |text: &str| -> Vec<String> {
            w.db.run_blocking(|tx| candidates(tx, text, 9)).unwrap().into_iter().map(|c| c.name).collect()
        };
        assert_eq!((names("e"), names("TEA"), names("zzz")), (vec!["Eve".into(), "team".into()], vec!["team".to_owned()], vec![]));
    }
}
