//! Pocket ID saying by itself who is there, over SCIM.

use super::*;

/// What Pocket ID has: its people with whether they are active, and its groups
/// with their names for people to read.
#[derive(Clone)]
struct There {
    people: Vec<(&'static str, bool)>,
    groups: Vec<(&'static str, &'static str, Vec<&'static str>)>,
}

/// Its side of it, step by step as `internal/scimsync/service.go` in 3.4.0.
struct Pusher<'a> {
    world: &'a World,
    token: String,
    /// It asks for 1000 at once.
    page: usize,
}

impl Pusher<'_> {
    async fn ask(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        let bearer = format!("Bearer {}", self.token);
        let mut headers = vec![("accept", "application/scim+json"), ("authorization", bearer.as_str())];
        if body.is_some() {
            headers.push(("content-type", "application/scim+json"));
        }
        let body = body.map_or(String::new(), |body| body.to_string());
        send(method, &format!("{}/scim/v2{path}", self.world.base), &headers, body).await
    }

    async fn list(&self, path: &str) -> Vec<Value> {
        let mut all: Vec<Value> = vec![];
        loop {
            let page = self.ask("GET", &format!("{path}?count={}&startIndex={}", self.page, all.len() + 1), None).await;
            assert_eq!(page.headers["content-type"], "application/scim+json");
            let page = page.ok();
            let these = page["Resources"].as_array().unwrap();
            all.extend(these.iter().cloned());
            if these.is_empty() || all.len() >= page["totalResults"].as_u64().unwrap() as usize {
                return all;
            }
        }
    }

    /// Makes what is here the same as there. Says what it had to do for that.
    async fn sync(&self, there: &There) -> Vec<String> {
        let mut done = vec![];
        let mut people = self.list("/Users").await;
        let groups = self.list("/Groups").await;
        let of = |all: &[Value], id: &str| all.iter().find(|one| one["externalId"] == id).cloned();
        for (who, active) in &there.people {
            let mut said = json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"], "externalId": who, "userName": who,
                "name": { "givenName": who, "familyName": "Example" }, "displayName": format!("{who} Example"), "active": active,
                "emails": [{ "value": format!("{who}@example.com"), "type": "work", "primary": true }],
            });
            match of(&people, who) {
                Some(here) => {
                    let parts = ["userName", "name", "displayName", "emails"];
                    if !active {
                        parts.iter().for_each(|part| said[*part] = here[*part].clone());
                    }
                    if parts.iter().any(|part| said[*part] != here[*part]) || here["active"] != *active {
                        self.ask("PUT", &format!("/Users/{}", here["id"].as_str().unwrap()), Some(said)).await.ok();
                        done.push(format!("change {who}"));
                    }
                }
                None => {
                    let made = self.ask("POST", "/Users", Some(said.clone())).await;
                    assert!(matches!(made.status, 200 | 201));
                    said["id"] = serde_json::from_slice::<Value>(&made.body).unwrap()["id"].clone();
                    people.push(said);
                    done.push(format!("add {who}"));
                }
            }
        }
        for here in &people {
            if !there.people.iter().any(|(who, _)| here["externalId"] == *who) {
                let gone = self.ask("DELETE", &format!("/Users/{}", here["id"].as_str().unwrap()), None).await;
                assert!(matches!(gone.status, 200 | 204 | 404));
                done.push(format!("remove {}", here["externalId"].as_str().unwrap()));
            }
        }
        for (id, name, members) in &there.groups {
            let mut members: Vec<_> = members.iter().filter_map(|who| of(&people, who)).map(|one| json!({ "value": one["id"] })).collect();
            let said = json!({ "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"], "externalId": id, "displayName": name, "members": members });
            match of(&groups, id) {
                Some(here) => {
                    let mut now = here["members"].as_array().expect("a list, even an empty one").clone();
                    let by_id = |one: &Value| one["value"].as_str().unwrap().to_owned();
                    now.sort_by_key(by_id);
                    members.sort_by_key(by_id);
                    if here["displayName"] != *name || now != members {
                        self.ask("PUT", &format!("/Groups/{}", here["id"].as_str().unwrap()), Some(said)).await.ok();
                        done.push(format!("change {id}"));
                    }
                }
                None => {
                    assert!(matches!(self.ask("POST", "/Groups", Some(said)).await.status, 200 | 201));
                    done.push(format!("add {id}"));
                }
            }
        }
        for here in &groups {
            if !there.groups.iter().any(|(id, ..)| here["externalId"] == *id) {
                self.ask("DELETE", &format!("/Groups/{}", here["id"].as_str().unwrap()), None).await;
                done.push(format!("remove {}", here["externalId"].as_str().unwrap()));
            }
        }
        done
    }
}

impl World {
    /// An administrator sets it up, and pastes that into Pocket ID.
    async fn pusher(&self, admin: &Person<'_>) -> Pusher<'_> {
        let made = admin.call("POST", "/api/admin/scim", json!({})).await.ok();
        assert!(made["address"].as_str().unwrap().ends_with("/scim/v2"));
        Pusher { world: self, token: made["token"].as_str().unwrap().to_owned(), page: 1000 }
    }

    /// For what goes on after an answer.
    async fn soon(&self) {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}

fn there() -> There {
    There {
        people: vec![("ann", true), ("bob", true), ("cat", true), ("zoe", true)],
        groups: vec![("g1", "Users", vec!["ann", "bob", "cat", "zoe"]), ("g2", "Admins", vec!["ann"]), ("g3", "Design Team", vec!["cat"])],
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pocket_id_says_what_groups_are_called() {
    let w = World::new().await;
    let (ann, bob, cat) = (w.administrator("ann").await, w.browser("bob").await, w.browser("cat").await);
    let mut pusher = w.pusher(&ann).await;
    pusher.page = 2;
    let mut there = there();
    assert_eq!(pusher.sync(&there).await.len(), 7);
    assert_eq!(pusher.sync(&there).await, Vec::<String>::new(), "it has to see that nothing changed");

    // Their short names tell which two are. Of “design” an administrator has to.
    let groups = ann.get("/api/admin/groups").await.ok();
    let labels = |groups: &Value| groups["provider"].as_array().unwrap().iter().map(|g| format!("{}={}", g["name"], g["label"]).replace('"', "")).collect::<Vec<_>>();
    assert_eq!(labels(&groups), ["admins=Admins", "design=design", "users=Users"]);
    let design = groups["scim"]["groups"].as_array().unwrap().iter().find(|g| g["display"] == "Design Team").unwrap().clone();
    assert_eq!((&design["name"], &design["members"]), (&Value::Null, &json!(1)));
    let path = format!("/api/admin/scim/groups/{}", design["id"].as_str().unwrap());
    assert_eq!(ann.call("PUT", &path, json!({ "name": "nobody" })).await.status, 400);
    ann.call("PUT", &path, json!({ "name": "design" })).await.ok();

    // So it says that wherever something is shared, and is found by both.
    let own = bob.space("My Files").await;
    let folder = bob.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok()["id"].as_str().unwrap().to_owned();
    for text in ["design", "team"] {
        let found = bob.get(&format!("/api/people?q={text}")).await.ok();
        assert_eq!((&found[0]["name"], &found[0]["principal"], &found[0]["kind"]), (&json!("Design Team"), &json!("design"), &json!("group")));
    }
    let to = json!({ "kind": "group", "principal": "design", "role": "viewer" });
    let shared = bob.call("PUT", &format!("/api/items/{folder}/sharing"), to).await.ok();
    assert_eq!((&shared["grants"][0]["name"], &shared["grants"][0]["principal"]), (&json!("Design Team"), &json!("design")));
    assert_eq!(cat.get(&format!("/api/items/{folder}")).await.status, 200);
    let taken = ann.call("POST", "/api/admin/groups", json!({ "name": "design team", "members": [] })).await;
    assert_eq!(taken.status, 400, "a group made here can't be called the same");

    // Another name there is another here. Which group it is stays known.
    there.groups[2].1 = "Design & Print";
    assert_eq!(pusher.sync(&there).await, ["change g3"]);
    assert_eq!(bob.get(&format!("/api/items/{folder}/sharing")).await.ok()["grants"][0]["name"], "Design & Print");
    assert_eq!(cat.get(&format!("/api/items/{folder}")).await.status, 200);

    let text = json!(log(&ann, "limit=1000").await).to_string();
    for part in ["set_up_scim", "push_person", "push_group", "name_group", "Design Team"] {
        assert!(text.contains(part), "{part}");
    }
    assert!(!text.contains(&pusher.token));

    // Without it, all is as before.
    ann.call("DELETE", "/api/admin/scim", json!({})).await.ok();
    assert_eq!(pusher.ask("GET", "/Users", None).await.status, 401);
    assert_eq!(bob.get(&format!("/api/items/{folder}/sharing")).await.ok()["grants"][0]["name"], "design");
    assert_eq!(ann.get("/api/admin/groups").await.ok()["scim"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_a_group_or_pocket_id_counts_at_once() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    let (web, mac) = (w.browser("cat").await, w.mac("cat").await);
    let pusher = w.pusher(&ann).await;
    let mut there = there();
    there.groups[2].1 = "Design";
    pusher.sync(&there).await;
    let own = bob.space("My Files").await;
    let folder = bob.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok()["id"].as_str().unwrap().to_owned();
    let folder = format!("/api/items/{folder}");
    bob.call("PUT", &format!("{folder}/sharing"), json!({ "kind": "group", "principal": "design", "role": "viewer" })).await.ok();
    assert_eq!((web.get(&folder).await.status, mac.get(&folder).await.status), (200, 200));

    // Cat leaves the group, and stays signed in.
    w.idp.people.lock().unwrap().get_mut("cat").unwrap().groups = vec!["users".into()];
    there.groups[2].2.clear();
    assert_eq!(pusher.sync(&there).await, ["change g3"]);
    assert_eq!((web.get(&folder).await.status, mac.get(&folder).await.status), (404, 404));
    assert_eq!((web.get("/api/me").await.status, mac.get("/api/me").await.status), (200, 200));

    // Back in it, her Mac asks at once. The browser is told by that too.
    w.idp.people.lock().unwrap().get_mut("cat").unwrap().groups.push("design".into());
    there.groups[2].2.push("cat");
    pusher.sync(&there).await;
    w.soon().await;
    assert_eq!((web.get(&folder).await.status, mac.get(&folder).await.status), (200, 200));

    // Disabled: all of it ends now, and what she made public rests.
    ann.call("PUT", "/api/admin/public-links/rules", json!({ "on": true, "password": false, "days": null })).await.ok();
    let hers = mac.space("My Files").await;
    let file = mac.put(&hers, "a.txt", b"one").await;
    let link = mac.call("POST", &format!("/api/items/{file}/public-links"), json!({})).await.ok();
    let token = link["address"].as_str().unwrap().split_once("/s/").unwrap().1.to_owned();
    let visit = async || w.raw("GET", &format!("/api/public/{token}")).await;
    assert_eq!(visit().await, 200);
    w.idp.people.lock().unwrap().get_mut("cat").unwrap().disabled = true;
    there.people[2].1 = false;
    assert_eq!(pusher.sync(&there).await, ["change cat"]);
    w.soon().await;
    assert_eq!((web.get("/api/me").await.status, mac.get("/api/me").await.status), (401, 401));
    assert_eq!(visit().await, 404);
    // Being let in again there isn't enough: only she can say that it is her.
    w.idp.people.lock().unwrap().get_mut("cat").unwrap().disabled = false;
    there.people[2].1 = true;
    pusher.sync(&there).await;
    assert_eq!((web.get("/api/me").await.status, visit().await), (401, 404));
    w.browser("cat").await;
    assert_eq!(visit().await, 200);

    // Leaving Pocket ID altogether is no different, and she can come back.
    let before = there.clone();
    let web = w.browser("cat").await;
    there.people.remove(2);
    there.groups.iter_mut().for_each(|group| group.2.retain(|who| *who != "cat"));
    assert!(pusher.sync(&there).await.contains(&"remove cat".to_owned()));
    assert_eq!((web.get("/api/me").await.status, visit().await), (401, 404));
    // No more is kept of anyone than that.
    there.people.retain(|(who, _)| *who != "zoe");
    pusher.sync(&there).await;
    let kept = w.app.db.run(|tx| Ok(tx.query_row("SELECT group_concat(subject || said) FROM scim_people WHERE NOT listed", (), |r| r.get::<_, String>(0))?));
    assert_eq!(kept.await.unwrap(), "cat{}");
    assert!(pusher.sync(&before).await.contains(&"add cat".to_owned()));
    assert_eq!(pusher.sync(&before).await, Vec::<String>::new());
}

/// Whoever got hold of the token may be a nuisance, but gets in nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn the_token_of_pocket_id_gives_nothing() {
    let w = World::new().await;
    let (ann, bob, bobs) = (w.administrator("ann").await, w.browser("bob").await, w.mac("bob").await);
    let pusher = w.pusher(&ann).await;
    let mut there = there();
    pusher.sync(&there).await;

    // It opens nothing else, and nothing else opens this.
    for path in ["/api/me", "/api/admin/users", "/api/audit/events"] {
        let bearer = format!("Bearer {}", pusher.token);
        assert_eq!(send("GET", &format!("{}{path}", w.base), &[("authorization", &bearer)], "").await.status, 401, "{path}");
    }
    for route in ["/Users", "/Groups", "/Users/x", "/Groups/x"] {
        assert_eq!(ann.get(&format!("/scim/v2{route}")).await.status, 401, "{route}");
        assert_eq!(w.raw("GET", &format!("/scim/v2{route}")).await, 401, "{route}");
    }
    let wrong = Pusher { world: &w, token: "filgruvan-scim-guess".into(), page: 9 };
    let refused = wrong.ask("GET", "/Users", None).await;
    assert_eq!((refused.status, serde_json::from_slice::<Value>(&refused.body).unwrap()["status"].clone()), (401, json!("401")));

    // Bob is no administrator for being called one.
    there.groups[1].2.push("bob");
    pusher.sync(&there).await;
    w.soon().await;
    assert_eq!(bob.get("/api/me").await.ok()["user"]["is_admin"], false);
    // Nor does he lose his Mac's files over a lie: Pocket ID is asked.
    there.people[1].1 = false;
    pusher.sync(&there).await;
    w.soon().await;
    assert_eq!((bob.get("/api/me").await.status, bobs.get("/api/me").await.status), (401, 200));
    // Everyone out of the group for this server: the same.
    there.groups[0].2.clear();
    pusher.sync(&there).await;
    w.soon().await;
    assert_eq!(bobs.get("/api/me").await.status, 200);

    // What makes no sense is refused, and what isn't there isn't found.
    for (path, body) in [("/Users", json!({ "externalId": " ", "userName": "x" })), ("/Groups", json!({ "externalId": "x", "displayName": " " }))] {
        assert_eq!(pusher.ask("POST", path, Some(body)).await.status, 400);
    }
    assert_eq!(pusher.ask("GET", "/Users?filter=userName%20eq%20%22bob%22", None).await.status, 400);
    for (method, path) in [("GET", "/Users/x"), ("DELETE", "/Users/x"), ("DELETE", "/Groups/x"), ("GET", "/Schemas")] {
        assert_eq!(pusher.ask(method, path, None).await.status, 404, "{method} {path}");
    }
    let person = pusher.list("/Users").await.remove(0);
    let other = json!({ "externalId": "zoe", "userName": "ann", "active": true });
    assert_eq!(pusher.ask("PUT", &format!("/Users/{}", person["id"].as_str().unwrap()), Some(other)).await.status, 400);

    // A new token is the only one.
    let ann = w.administrator("ann").await;
    let next = w.pusher(&ann).await;
    assert_eq!((pusher.ask("GET", "/Users", None).await.status, next.list("/Users").await.len()), (401, 4));
}
