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
        "SELECT g.kind, g.principal, coalesce(u.name, t.name, p.display, g.principal), g.role = 'editor', g.created_at, b.name
         FROM grants g LEFT JOIN users u ON g.kind = 'user' AND u.id = g.principal
         LEFT JOIN teams t ON g.kind = 'local' AND t.id = g.principal
         LEFT JOIN scim_groups p ON g.kind = 'group' AND p.name = g.principal LEFT JOIN users b ON b.id = g.created_by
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
    let may = if role.is_some() { folder.can_share } else { access.may_share(&folder.zone) };
    if !may && !leaving {
        return Err(Error::Forbidden("Only those who can change the space this folder is in can share it."));
    }
    let Some(role) = role else { return end(db, &access.by, id, to) };
    if is_gone(db, id)? {
        return Err(Error::NotFound);
    }
    if to.kind == "user" && home(db, &folder.home)?.owner.as_ref() == Some(&to.principal) {
        return Err(Error::Invalid("It is already theirs.".into()));
    }
    if to.kind == "group" && !provider_groups(db)?.contains(&to.principal) {
        return Err(Error::Invalid(UNKNOWN.into()));
    }
    grant(db, &access.by, id, to, role)?;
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
        _ => return Ok(group_label(db, &of.principal)?),
    };
    Ok(db.query_row(query, [&of.principal], |r| r.get(0)).optional()?.unwrap_or_else(|| "someone".into()))
}

/// For a folder or a space. Whether the one who asks may do this has been checked.
pub fn grant(db: &Connection, by: &By, folder: &str, to: &Principal, role: Role) -> Result<()> {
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
    let was = "SELECT role = 'editor' FROM grants WHERE folder = ?1 AND kind = ?2 AND principal = ?3";
    let was = db.query_row(was, (folder, &to.kind, &to.principal), |r| r.get(0)).optional()?;
    let was = was.map(|editor| if editor { Role::Editor } else { Role::Viewer });
    let entry = |event| log(db, by, event, folder, to, Some(role));
    match was {
        None => entry(Event::Share)?.save(db)?,
        Some(was) if was != role => entry(Event::ChangeRole)?.with("was", was).save(db)?,
        Some(_) => {}
    }
    db.execute(
        "INSERT INTO grants VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (folder, kind, principal) DO UPDATE SET role = excluded.role",
        (folder, &to.kind, &to.principal, in_db(role), now(), by.person()),
    )?;
    if zone != folder {
        // It becomes a zone of its own, but for what is in the trash there: that
        // was thrown away before anyone new could see it.
        // A shared folder in the trash belongs to the zone of the folder it is in.
        let mut query = db.prepare_cached(&format!(
            "{KEPT} SELECT n.id FROM nodes n JOIN down ON n.parent = down.id JOIN nodes up ON up.id = n.parent
             WHERE n.trashed_at IS NOT NULL AND n.zone = n.id AND up.zone = ?2"
        ))?;
        let trashed = query.query_map((folder, &zone), |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        trashed.iter().try_for_each(|id| leave_above(db, id, folder, &zone))?;
        let mut query = db.prepare_cached(&format!(
            "{KEPT} SELECT n.id, n.zone FROM down CROSS JOIN nodes n ON n.id = down.id WHERE n.zone = ?2"
        ))?;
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
pub fn end(db: &Connection, by: &By, folder: &str, to: &Principal) -> Result<String> {
    let what = describe(db, folder, to, None)?;
    let entry = log(db, by, Event::Unshare, folder, to, None)?;
    let gone = db.execute(
        "DELETE FROM grants WHERE folder = ?1 AND kind = ?2 AND principal = ?3",
        (folder, &to.kind, &to.principal),
    )?;
    if gone == 0 {
        return Err(Error::NotFound);
    }
    entry.save(db)?;
    settle(db, folder)?;
    Ok(what)
}

fn log(db: &Connection, by: &By, event: Event, folder: &str, to: &Principal, role: Option<Role>) -> Result<Entry> {
    let entry = Entry::new(event, by).item(db, folder)?.about(&to.kind, &to.principal, &name(db, to)?);
    let entry = entry.saying(describe(db, folder, to, role)?);
    Ok(if let Some(role) = role { entry.with("role", role) } else { entry })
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
pub fn end_all(db: &Connection, by: &By, to: &Principal) -> Result<()> {
    let mut query = db.prepare("DELETE FROM grants WHERE kind = ?1 AND principal = ?2 RETURNING folder")?;
    let folders = query.query_map((&to.kind, &to.principal), |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    folders.iter().try_for_each(|folder| {
        log(db, by, Event::Unshare, folder, to, None)?.save(db)?;
        settle(db, folder)
    })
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

/// What a group from Pocket ID is called for people to read: as it said over
/// SCIM, or else its name.
fn group_label(db: &Connection, name: &str) -> rusqlite::Result<String> {
    let mut query = db.prepare_cached("SELECT display FROM scim_groups WHERE name = ?1")?;
    Ok(query.query_row([name], |r| r.get(0)).optional()?.unwrap_or_else(|| name.to_owned()))
}

/// A group from Pocket ID.
#[derive(Debug, Serialize)]
pub struct ProviderGroup {
    pub name: String,
    pub label: String,
}

/// The same with what to call them.
pub fn labelled_groups(db: &Connection) -> Result<Vec<ProviderGroup>> {
    let names = provider_groups(db)?.into_iter();
    let mut groups = names.map(|name| Ok(ProviderGroup { label: group_label(db, &name)?, name })).collect::<Result<Vec<_>>>()?;
    groups.sort_by_cached_key(|group| name_key(&group.label));
    Ok(groups)
}

/// People and groups with all of these words in their name or address.
pub fn candidates(db: &Connection, text: &str, limit: usize) -> Result<Vec<Candidate>> {
    let words: Vec<String> = text.split_whitespace().map(name_key).collect();
    let to = |kind: &str, principal: String| Principal { kind: kind.into(), principal };
    let mut query = db.prepare_cached("SELECT id, name, email FROM users ORDER BY name COLLATE NOCASE")?;
    let people = query.query_map((), |r| Ok(Candidate { to: to("user", r.get(0)?), name: r.get(1)?, detail: r.get(2)? }))?;
    let mut all = people.collect::<rusqlite::Result<Vec<_>>>()?;
    let teams = teams(db)?.into_iter().map(|team| (to("local", team.id), team.name));
    let groups = labelled_groups(db)?.into_iter().map(|group| (to("group", group.name), group.label));
    all.extend(teams.chain(groups).map(|(to, name)| Candidate { to, name, detail: String::new() }));
    all.retain(|c| {
        // A group is also found by its name in Pocket ID.
        let more = if c.to.kind == "group" { &c.to.principal } else { &c.detail };
        let text = name_key(&format!("{} {more}", c.name));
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
    // Pocket ID may have got one of its name later. It can keep that.
    let kept = other.is_some() && other.as_deref() == id;
    if !kept && (other.is_some() || labelled_groups(db)?.iter().any(|group| name_key(&group.name) == key || name_key(&group.label) == key)) {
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
pub fn delete_team(db: &Connection, by: &By, id: &str) -> Result<String> {
    end_all(db, by, &Principal { kind: "local".into(), principal: id.into() })?;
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
            // Something in the trash may keep the zone it had, but that is above it.
            let lost = "WITH RECURSIVE up(id, at, zone) AS (SELECT id, id, zone FROM nodes UNION ALL
                SELECT up.id, n.parent, up.zone FROM up JOIN nodes n ON n.id = up.at WHERE n.parent IS NOT NULL)
                SELECT count(*) FROM nodes n WHERE NOT EXISTS (SELECT 1 FROM up WHERE up.id = n.id AND up.at = n.zone)";
            for query in [wrong, far, lost] {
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
        assert_eq!(seen.owner.as_deref(), Some("Ann"));
        assert_eq!(w.seen(&w.bob, &inside.id).unwrap().owner, None, "only said of the folder itself");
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
        assert!(hers.is_share && !hers.fixed && hers.can_share && hers.owner.is_none());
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
    fn a_role_reversal_between_pages_repairs_already_delivered_items() {
        for (start, temporary) in [(Role::Editor, Role::Viewer), (Role::Viewer, Role::Editor)] {
            let w = World::new();
            let folder = w.folder(&w.own, "Reports");
            let file = w.file(&folder.id, "Notes");
            w.share(&folder, "bob", start);
            let since = w.bob(cursor).unwrap();
            w.share(&folder, "bob", temporary);
            let first = w.bob(|db, a| changes(db, a, &since, 1)).unwrap();
            assert!(first.more);
            assert_eq!(first.changed[0].role, temporary);
            w.share(&folder, "bob", start);
            // A client upgrading mid-comparison still holds the old
            // server's unmarked starting stamp and the target/progress.
            let (_, progress) = first.cursor.split_once('-').unwrap();
            let legacy = format!("{}-{progress}", since.split_once('-').unwrap().0);
            let (changed, deleted) = follow(&w, &w.bob, legacy, 1);
            assert!(changed.contains(&first.changed[0].id) && deleted.is_empty());

            let mut since = first.cursor;
            let mut repaired = vec![];
            // Two item pages, the end of the comparison and the regular feed.
            for _ in 0..4 {
                let page = w.bob(|db, a| changes(db, a, &since, 1)).unwrap();
                assert!(page.deleted.is_empty());
                for item in page.changed {
                    assert!(item.id == folder.id || item.id == file.id);
                    assert_eq!(item.role, start);
                    repaired.push(item.id);
                }
                since = page.cursor;
                if !page.more {
                    break;
                }
            }
            assert_eq!(since, w.bob(cursor).unwrap());
            assert!(repaired.contains(&first.changed[0].id));
        }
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
        // A shared folder goes along with its shares.
        let sub = w.folder(&plans.id, "sub");
        w.share(&sub, "eve", Role::Viewer);
        w.changed(&w.ann, &sub, into(&w.own)).unwrap();
        w.check_zones();
        assert!(not_found(w.seen(&w.bob, &sub.id)) && w.seen(&eve, &sub.id).is_ok());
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

    fn trash_of(w: &World, user: &User) -> Vec<String> {
        w.as_user(user, all_trash).unwrap().into_iter().map(|trashed| trashed.item.name).collect()
    }

    fn own_of(w: &World, user: &User) -> String {
        w.as_user(user, |db, a| Ok(spaces(db, a)?.remove(0).id)).unwrap()
    }

    #[test]
    fn what_was_thrown_away_before_stays_private() {
        // Bob takes the folder it was in, or deletes that for good.
        for deletes in [false, true] {
            let w = World::new();
            let plans = w.folder(&w.own, "Plans");
            let inner = w.folder(&plans.id, "inner");
            let (old, open) = (w.file(&inner.id, "old"), w.file(&inner.id, "open"));
            w.changed(&w.ann, &old, trashed(true)).unwrap();
            w.share(&plans, "bob", Role::Editor);
            if deletes {
                w.changed(&w.bob, &inner, trashed(true)).unwrap();
                w.bob(|db, a| delete(db, a, &inner.id, None, None, true)).unwrap();
            } else {
                w.changed(&w.bob, &inner, into(&own_of(&w, &w.bob))).unwrap();
                assert!(w.seen(&w.bob, &open.id).is_ok() && not_found(w.seen(&w.ann, &open.id)));
            }
            assert!(trash_of(&w, &w.bob).is_empty() && not_found(w.seen(&w.bob, &old.id)));
            assert_eq!(trash_of(&w, &w.ann), ["old"]);
            w.check_zones();
            // It comes back where it was private.
            assert_eq!(w.changed(&w.ann, &old, trashed(false)).unwrap().parent.as_ref(), Some(&w.own));
        }
        // Ann moves a private folder to where Bob is, or puts it back there.
        let w = World::new();
        let plans = w.folder(&w.own, "Plans");
        let (moved, back) = (w.folder(&w.own, "moved"), w.folder(&plans.id, "back"));
        for folder in [&moved, &back] {
            let inner = w.folder(&folder.id, "inner");
            let deep = w.file(&inner.id, "deep");
            w.changed(&w.ann, &deep, trashed(true)).unwrap();
            w.changed(&w.ann, &inner, trashed(true)).unwrap();
        }
        w.changed(&w.ann, &back, trashed(true)).unwrap();
        w.share(&plans, "bob", Role::Editor);
        w.changed(&w.ann, &moved, into(&plans.id)).unwrap();
        w.changed(&w.ann, &back, trashed(false)).unwrap();
        assert!(w.seen(&w.bob, &moved.id).is_ok() && w.seen(&w.bob, &back.id).is_ok());
        assert!(trash_of(&w, &w.bob).is_empty());
        assert_eq!(trash_of(&w, &w.ann).len(), 4);
        w.check_zones();
    }

    #[test]
    fn a_shared_folder_in_the_trash_stays_out_of_a_new_share() {
        let w = World::new();
        let eve = w.eve();
        let outer = w.folder(&w.own, "Outer");
        let plans = w.folder(&outer.id, "Plans");
        let file = w.file(&plans.id, "f");
        w.share(&plans, "eve", Role::Viewer);
        w.changed(&w.ann, &plans, trashed(true)).unwrap();
        w.share(&outer, "bob", Role::Editor);
        w.check_zones();
        assert!(trash_of(&w, &w.bob).is_empty() && not_found(w.seen(&w.bob, &file.id)));
        // Ending that share while it is in there doesn't show it either.
        w.unshare(&plans, "eve");
        w.check_zones();
        assert!(trash_of(&w, &w.bob).is_empty() && not_found(w.seen(&w.bob, &file.id)));
        w.changed(&w.ann, &plans, trashed(false)).unwrap();
        assert!(not_found(w.seen(&w.bob, &file.id)) && not_found(w.seen(&eve, &file.id)));
    }

    #[test]
    fn an_editor_cant_bring_in_other_people() {
        let w = World::new();
        let eve = w.eve();
        let plans = w.folder(&w.own, "Plans");
        let inner = w.folder(&plans.id, "inner");
        let deep = w.folder(&inner.id, "deep");
        w.share(&plans, "bob", Role::Editor);
        let give = |folder: &Item, role| w.bob(|db, a| share(db, a, &folder.id, &to("user", "eve"), role));
        assert!(forbidden(give(&deep, Some(Role::Editor))));
        // It is his in his own space, so there he may share it, but not take that along.
        w.changed(&w.bob, &inner, into(&own_of(&w, &w.bob))).unwrap();
        give(&deep, Some(Role::Editor)).unwrap();
        assert!(forbidden(w.changed(&w.bob, &inner, into(&plans.id))));
        w.changed(&w.bob, &inner, trashed(true)).unwrap();
        assert!(forbidden(w.changed(&w.bob, &inner, into(&plans.id))));
        w.changed(&w.bob, &inner, trashed(false)).unwrap();
        give(&deep, None).unwrap();
        w.changed(&w.bob, &inner, into(&plans.id)).unwrap();
        assert!(not_found(w.seen(&eve, &deep.id)));
        // One that is in the trash stays behind, so it doesn't count.
        let his = w.bob(|db, a| create_folder(db, a, &spaces(db, a)?[0].id, "his", &Details::default())).unwrap();
        let old = w.bob(|db, a| create_folder(db, a, &his.id, "old", &Details::default())).unwrap();
        give(&old, Some(Role::Viewer)).unwrap();
        w.changed(&w.bob, &old, trashed(true)).unwrap();
        w.changed(&w.bob, &his, into(&plans.id)).unwrap();
        // Within what Ann shares he may move her shared folders, but not take them away.
        w.share(&deep, "eve", Role::Viewer);
        w.changed(&w.bob, &deep, into(&plans.id)).unwrap();
        w.changed(&w.bob, &deep, into(&inner.id)).unwrap();
        for folder in [&deep, &inner] {
            assert!(forbidden(w.changed(&w.bob, folder, into(&own_of(&w, &w.bob)))));
        }
        w.changed(&w.ann, &deep, into(&w.own)).unwrap();
        w.changed(&w.ann, &deep, into(&plans.id)).unwrap();
        assert!(w.seen(&eve, &deep.id).is_ok());
        w.check_zones();
    }

    /// Who could see an item but for the trash, worked out without zones above it.
    fn audience(db: &Connection, id: &str) -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        let line = line_of(db, id).unwrap();
        let zone = &line.last().unwrap().zone;
        // Its own zone, then that of the folder each shared folder is in.
        let mut next = line.iter().find(|step| step.id == *zone);
        while let Some(root) = next {
            let owner = home(db, &root.id).ok().and_then(|home| home.owner);
            all.extend(owner);
            for grant in grants(db, &root.id).unwrap() {
                all.extend(match grant.to.kind.as_str() {
                    "user" => vec![grant.to.principal],
                    _ => vec!["ann".into(), "bob".into()],
                });
            }
            let above = line.iter().take_while(|step| step.id != root.id).last();
            next = above.map(|up| line.iter().find(|step| step.id == up.zone).expect("a zone that isn’t above it"));
        }
        all
    }

    /// Three people move, share, delete and put back at random. Nobody may get
    /// to see what was in the trash before, unless it is shared with them.
    #[test]
    fn random_work_shows_nobody_older_trash() {
        for seed in 1..=60_u64 {
            let w = World::new();
            let users = [w.ann.clone(), w.bob.clone(), w.eve()];
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut pick = |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 11) as usize % n
            };
            let mut ids = vec![w.own.clone(), w.team.clone(), own_of(&w, &users[1]), own_of(&w, &users[2])];
            for step in 0..150 {
                let (user, id, other) = (&users[pick(3)], ids[pick(ids.len())].clone(), ids[pick(ids.len())].clone());
                let with = [to("user", "bob"), to("user", "eve"), to("user", "ann"), to("group", "team")][pick(4)].clone();
                let role = [Some(Role::Viewer), Some(Role::Editor), None][pick(3)];
                let what = pick(10);
                let made = w.db.run_blocking(|tx| {
                    let gone = |id: &String| is_gone(tx, id).unwrap_or(false);
                    let before: Vec<_> = ids.iter().filter(|id| gone(id)).map(|id| (id.clone(), audience(tx, id))).collect();
                    let was_shared = !grants(tx, &id)?.is_empty();
                    let access = Access::of(tx, user)?;
                    let patch = |patch: Patch| update(tx, &access, &id, &patch).map(|_| None);
                    let done = match what {
                        0..3 => create_folder(tx, &access, &id, &format!("n{step}"), &Details::default()).map(|i| Some(i.id)),
                        3 | 4 => patch(into(&other)),
                        5 => patch(trashed(true)),
                        6 => patch(trashed(false)),
                        7 => delete(tx, &access, &id, None, None, true).map(|_| None),
                        _ => share(tx, &access, &id, &with, role).map(|_| None),
                    };
                    if let Err(Error::Internal(why)) = &done {
                        panic!("seed {seed}, step {step}: {why}");
                    }
                    for (item, could) in before.iter().filter(|(id, _)| gone(id)) {
                        let can = audience(tx, item);
                        let shared = what >= 8 && was_shared;
                        assert!(shared || can.is_subset(could), "seed {seed}, step {step}, {what}: {could:?} to {can:?}");
                    }
                    Ok(done.ok().flatten())
                });
                ids.extend(made.unwrap());
                w.check_zones();
            }
        }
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
        // Pocket ID gets one of that name later: this one can still be changed.
        w.db.run_blocking(|tx| Ok(tx.execute("UPDATE users SET groups = '[\"family\"]' WHERE id = 'eve'", ())?)).unwrap();
        save(Some(&id), "Family", &["eve"]).unwrap();
        w.db.run_blocking(|tx| Ok(tx.execute("UPDATE users SET groups = '[]' WHERE id = 'eve'", ())?)).unwrap();
        w.ann(|db, a| share(db, a, &plans.id, &to("local", &id), Some(Role::Viewer))).unwrap();
        assert!(w.seen(&eve, &plans.id).is_ok() && not_found(w.seen(&w.bob, &plans.id)));
        // Out of the group: her Mac hears it.
        let since = w.as_user(&eve, cursor).unwrap();
        save(Some(&id), "Kin", &["bob"]).unwrap();
        assert!(not_found(w.seen(&eve, &plans.id)) && w.seen(&w.bob, &plans.id).is_ok());
        assert_eq!(follow(&w, &eve, since, 9), (vec![], vec![plans.id.clone()]));
        assert_eq!(w.db.run_blocking(|tx| all(tx)).unwrap()[0].grant.name, "Kin");
        w.db.run_blocking(|tx| delete_team(tx, &By::server(), &id)).unwrap();
        assert!(not_found(w.seen(&w.bob, &plans.id)));
        w.check_zones();
        let names = |text: &str| -> Vec<String> {
            w.db.run_blocking(|tx| candidates(tx, text, 9)).unwrap().into_iter().map(|c| c.name).collect()
        };
        assert_eq!((names("e"), names("TEA"), names("zzz")), (vec!["Eve".into(), "team".into()], vec!["team".to_owned()], vec![]));
    }
}
