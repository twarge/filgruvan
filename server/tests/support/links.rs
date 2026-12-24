//! Public links, as someone finds them who isn't signed in.

use super::*;

/// Someone with a link, and nothing else.
struct Visitor<'a> {
    world: &'a World,
    token: String,
    cookie: Option<String>,
}

impl World {
    fn visitor(&self, address: &Value) -> Visitor<'_> {
        let (_, token) = address.as_str().unwrap().split_once("/s/").unwrap();
        Visitor { world: self, token: token.into(), cookie: None }
    }
}

impl Visitor<'_> {
    async fn send(&self, method: &str, path: &str, more: &[(&str, &str)], body: String) -> Answer {
        let mut headers = vec![("content-type", "application/json")];
        headers.extend(self.cookie.as_deref().map(|cookie| ("cookie", cookie)));
        headers.extend(more);
        send(method, &format!("{}/api/public/{}{path}", self.world.base, self.token), &headers, body).await
    }
    async fn get(&self, path: &str) -> Answer {
        self.send("GET", path, &[], String::new()).await
    }
    async fn content(&self, id: &Value, query: &str) -> Answer {
        self.get(&format!("/items/{}/content{query}", id.as_str().unwrap())).await
    }
    async fn unlock(&mut self, password: &str) -> Answer {
        let answer = self.send("POST", "/password", &[], json!({ "password": password }).to_string()).await;
        self.cookie = answer.cookie("filgruvan-link").or(self.cookie.take());
        answer
    }
}

impl Person<'_> {
    async fn allow(&self, rules: Value) -> Answer {
        self.call("PUT", "/api/admin/public-links/rules", rules).await
    }
    async fn publish(&self, item: &str, new: Value) -> Value {
        self.call("POST", &format!("/api/items/{item}/public-links"), new).await.ok()
    }
    async fn folder(&self, parent: &str, name: &str) -> String {
        let made = self.call("POST", "/api/folders", json!({ "parent": parent, "name": name })).await.ok();
        made["id"].as_str().unwrap().to_owned()
    }
}

/// The names and ids of what an answer lists.
fn listed(answer: Value) -> std::collections::BTreeMap<String, Value> {
    answer["items"].as_array().unwrap().iter().map(|i| (i["name"].as_str().unwrap().to_owned(), i["id"].clone())).collect()
}

fn header<'a>(answer: &'a Answer, name: &str) -> &'a str {
    answer.headers.get(name).map_or("", |v| v.to_str().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_visitor_sees_the_folder_and_only_that() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    let own = bob.space("My Files").await;
    let private = bob.folder(&own, "Private things").await;
    let folder = bob.folder(&private, "Holiday").await;
    let beside = bob.put(&private, "beside.txt", b"nobody's business").await;
    let old = bob.put(&folder, "note.txt", b"the first draft").await;
    bob.upload(b"hello", json!({ "item": old })).await.ok();
    let inside = bob.folder(&folder, "Inside").await;
    let photo = bob.put(&inside, "photo.png", PNG).await;

    // Off, until an administrator allows it.
    let path = format!("/api/items/{folder}/public-links");
    let refused = bob.call("POST", &path, json!({})).await;
    assert_eq!((refused.status, refused.code()), (403, "forbidden".into()));
    assert_eq!(bob.allow(json!({ "on": true })).await.status, 403);
    assert_eq!(bob.get("/api/me").await.ok()["public_links"]["on"], false);
    ann.allow(json!({ "on": true })).await.ok();
    let made = bob.publish(&folder, json!({ "label": "For Dan" })).await;
    let link = w.visitor(&made["address"]);
    assert!(link.token.len() == 43 && !made["link"].to_string().contains(&link.token));

    let top = link.get("").await;
    let text = String::from_utf8_lossy(&top.body).into_owned();
    for secret in ["Private", "beside", "Bob", "Dan", "bob", "My Files", &own, &private, "role", "space"] {
        assert!(!text.contains(secret), "it tells of {secret}: {text}");
    }
    let top = top.ok();
    assert_eq!(top["path"].as_array().unwrap().len(), 1);
    assert_eq!(listed(top.clone()).keys().collect::<Vec<_>>(), ["Inside", "note.txt"]);
    let deeper = link.get(&format!("/items/{inside}")).await.ok();
    assert_eq!(deeper["path"].as_array().unwrap().iter().map(|s| &s["name"]).collect::<Vec<_>>(), ["Holiday", "Inside"]);
    let ids = listed(top);
    assert_eq!(&link.content(&ids["note.txt"], "").await.body[..], b"hello");
    // There is no way to ask for an older version, or for anything outside.
    let version = bob.get(&format!("/api/items/{old}/versions")).await.ok()[1]["id"].as_str().unwrap().to_owned();
    assert_eq!(&link.content(&ids["note.txt"], &format!("?version={version}")).await.body[..], b"hello");
    for id in [&own, &private, &beside, "none", ".."] {
        for path in [format!("/items/{id}"), format!("/items/{id}/content"), format!("/items/{id}/zip")] {
            assert_eq!(link.get(&path).await.status, 404, "{path}");
        }
    }
    // The link opens nothing else here, in whatever way it is sent.
    for (name, value) in [("authorization", format!("Bearer {}", link.token)), ("cookie", format!("filgruvan-session={}", link.token))] {
        let url = format!("{}/api/items/{photo}", w.base);
        assert_eq!(send("GET", &url, &[(name, &value)], "").await.status, 401);
    }
    // Being signed in makes no difference to what it shows.
    let cookie = w.administrator("ann").await.credential.1;
    let (known, unknown) = (link.send("GET", "", &[("cookie", &cookie)], String::new()).await, link.get("").await);
    assert_eq!(known.body, unknown.body);
    // What goes in the trash is gone for visitors.
    let seen = bob.get(&format!("/api/items/{inside}")).await.ok();
    let trash = json!({ "trashed": true, "base": seen["content_rev"], "seen": seen["meta_rev"] });
    bob.call("PATCH", &format!("/api/items/{inside}"), trash).await.ok();
    assert_eq!(link.get(&format!("/items/{photo}/content")).await.status, 404);
    assert_eq!(listed(link.get("").await.ok()).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_does_not_work_says_the_same_whatever_the_reason() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.browser("bob").await);
    ann.allow(json!({ "on": true })).await.ok();
    let own = bob.space("My Files").await;
    let file = bob.put(&own, "a.txt", b"hello").await;
    let mut dead = vec![w.visitor(&json!("/s/never-was-one"))];
    // Its end has come.
    let made = bob.publish(&file, json!({ "expires": filgruvan::db::now() + 60_000 })).await;
    let id = made["link"]["id"].as_str().unwrap().to_owned();
    w.app.db.run(move |tx| Ok(tx.execute("UPDATE links SET expires_at = 1 WHERE id = ?1", [id])?)).await.unwrap();
    dead.push(w.visitor(&made["address"]));
    // It was turned off, by its maker or an administrator.
    for (who, path) in [(&bob, "/api/public-links"), (&ann, "/api/admin/public-links")] {
        let made = bob.publish(&file, json!({ "password": "correct horse" })).await;
        let link = w.visitor(&made["address"]);
        assert_eq!(link.get("").await.code(), "link_locked");
        assert_eq!(bob.call("DELETE", &format!("/api/admin/public-links/{}", made["link"]["id"].as_str().unwrap()), json!({})).await.status, 403);
        who.call("DELETE", &format!("{path}/{}", made["link"]["id"].as_str().unwrap()), json!({})).await.ok();
        dead.push(link);
    }
    // It has another address now.
    let made = bob.publish(&file, json!({})).await;
    let before = w.visitor(&made["address"]);
    assert_eq!(before.get("").await.status, 200);
    let new = bob.call("PATCH", &format!("/api/public-links/{}", made["link"]["id"].as_str().unwrap()), json!({ "renew": true })).await.ok();
    dead.push(before);
    assert_eq!(w.visitor(&new["address"]).get("").await.status, 200);

    let mut answers = std::collections::BTreeSet::new();
    for link in &mut dead {
        for path in ["", &format!("/items/{file}"), &format!("/items/{file}/content"), &format!("/items/{file}/zip")] {
            let answer = link.get(path).await;
            answers.insert((answer.status, String::from_utf8_lossy(&answer.body).into_owned()));
        }
        let answer = link.unlock("correct horse").await;
        assert!(link.cookie.is_none());
        answers.insert((answer.status, String::from_utf8_lossy(&answer.body).into_owned()));
    }
    // Switched off for the whole server, those that worked say so too.
    ann.allow(json!({ "on": false })).await.ok();
    let answer = w.visitor(&new["address"]).get("").await;
    answers.insert((answer.status, String::from_utf8_lossy(&answer.body).into_owned()));
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers.first().unwrap().0, 404);
    // Nor does the page itself, or what the browser is told with it.
    let pages = [&new["address"], &json!("/s/never-was-one")].map(|address| format!("{}/s/{}", w.base, w.visitor(address).token));
    let [real, unreal] = [send("GET", &pages[0], &[], "").await, send("GET", &pages[1], &[], "").await];
    assert_eq!((real.status, &real.body), (unreal.status, &unreal.body));
    assert_eq!((header(&real, "x-robots-tag"), header(&real, "referrer-policy"), header(&real, "cache-control")), ("noindex, nofollow, noarchive", "no-referrer", "no-store"));
    assert!(header(&real, "content-security-policy").contains("frame-ancestors 'none'") && header(&real, "set-cookie").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_is_asked_for_and_guessing_locks_out_only_who_guesses() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.browser("bob").await);
    ann.allow(json!({ "on": true })).await.ok();
    let own = bob.space("My Files").await;
    let file = bob.put(&own, "secret plan.txt", b"hello").await;
    let path = format!("/api/items/{file}/public-links");
    assert_eq!(bob.call("POST", &path, json!({ "password": "short" })).await.status, 400);
    let made = bob.publish(&file, json!({ "password": "correct horse" })).await;
    let other = bob.publish(&file, json!({ "password": "correct horse" })).await;
    let mut link = w.visitor(&made["address"]);
    for path in ["", &format!("/items/{file}"), &format!("/items/{file}/content"), &format!("/items/{file}/zip")] {
        let answer = link.get(path).await;
        assert_eq!((answer.status, answer.code()), (403, "link_locked".into()));
        assert!(!String::from_utf8_lossy(&answer.body).contains("plan"), "not even its name");
    }
    assert_eq!(link.unlock("wrong horse").await.code(), "wrong_password");
    assert!(link.cookie.is_none());
    let right = link.unlock("correct horse").await;
    let set = header(&right, "set-cookie").to_owned();
    for part in ["HttpOnly", "SameSite=Strict", &format!("Path=/api/public/{}", link.token)] {
        assert!(set.contains(part), "{set}");
    }
    assert_eq!(link.get("").await.ok()["item"]["name"], "secret plan.txt");
    // It is for this link only, though the other has the same password.
    let other = Visitor { cookie: link.cookie.clone(), ..w.visitor(&other["address"]) };
    assert_eq!(other.get("").await.code(), "link_locked");
    // Neither the password nor what is kept of it can be read back.
    let list = bob.get(&path).await.ok();
    assert_eq!(list["links"][0]["password"], true);
    assert!(!list.to_string().contains("horse") && !list.to_string().contains("salt") && !list.to_string().contains(&link.token));

    // Another password makes the old tickets void.
    let id = made["link"]["id"].as_str().unwrap();
    bob.call("PATCH", &format!("/api/public-links/{id}"), json!({ "password": "another horse" })).await.ok();
    assert_eq!(link.get("").await.code(), "link_locked");
    for _ in 0..10 {
        assert_eq!(link.unlock("correct horse").await.code(), "wrong_password");
    }
    let answer = link.unlock("another horse").await;
    assert_eq!((answer.status, answer.code()), (429, "too_many".into()));
    // From elsewhere it still opens: this link, and at this address another.
    drop(w.app.visitors.check(id, "192.0.2.7").await.unwrap());
    let mut other = Visitor { cookie: None, ..other };
    assert_eq!(other.unlock("correct horse").await.status, 200);
    // Without a password, it opens at once.
    bob.call("PATCH", &format!("/api/public-links/{id}"), json!({ "password": null })).await.ok();
    assert_eq!(link.get("").await.status, 200);
}

/// What people store must not run as a page of this server.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_is_shared_runs_here() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
    ann.allow(json!({ "on": true })).await.ok();
    let own = ann.space("My Files").await;
    let folder = ann.folder(&own, "Site").await;
    let script = b"<html><script>alert(document.domain)</script></html>";
    for name in ["page.html", "page.HTM", "drawing.svg", "feed.xhtml", "odd", "script.js", "text.txt", "photo.png", "paper.pdf"] {
        ann.put(&folder, name, script).await;
    }
    let link = w.visitor(&ann.publish(&folder, json!({})).await["address"]);
    for (name, id) in listed(link.get("").await.ok()) {
        for query in ["", "?inline=1"] {
            let answer = link.content(&id, query).await;
            let (kind, how, policy) = (header(&answer, "content-type"), header(&answer, "content-disposition"), header(&answer, "content-security-policy"));
            let shown = !query.is_empty() && ["script.js", "text.txt", "photo.png", "paper.pdf"].contains(&name.as_str());
            assert_eq!(how.split(';').next().unwrap(), if shown { "inline" } else { "attachment" }, "{name}");
            assert!(!kind.contains("html") && !kind.contains("svg") && !kind.contains("javascript"), "{name}: {kind}");
            assert!(shown || kind == "application/octet-stream", "{name}: {kind}");
            assert!(policy.contains("default-src 'none'") && !policy.contains("script-src"), "{policy}");
            assert!(policy.starts_with("sandbox") || name == "paper.pdf", "{policy}");
            assert_eq!((header(&answer, "x-content-type-options"), header(&answer, "x-robots-tag")), ("nosniff", "noindex, nofollow, noarchive"));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_comes_as_an_archive() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
    ann.allow(json!({ "on": true })).await.ok();
    let own = ann.space("My Files").await;
    let folder = ann.folder(&own, "Holiday").await;
    let inside = ann.folder(&folder, "Åre").await;
    let large = sample(CHUNK as usize + 1000);
    ann.put(&inside, "large.bin", &large).await;
    ann.put(&folder, "empty.txt", b"").await;
    let object = ann.raw("POST", "/api/uploads/small", &[], "in it").await.ok()["id"].clone();
    let entries = json!([{ "path": "Contents", "kind": "folder" }, { "path": "Contents/a", "kind": "file", "object": object }]);
    let save = json!({ "key": "k".repeat(32), "parent": folder, "name": "Notes.rtfd", "entries": entries });
    let package = ann.call("POST", "/api/packages", save).await.ok()["item"]["id"].clone();
    let link = w.visitor(&ann.publish(&folder, json!({})).await["address"]);
    let unpack = |archive: &[u8]| {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.zip"), archive).unwrap();
        let done = std::process::Command::new("unzip").arg("-q").arg("a.zip").current_dir(dir.path()).status().unwrap();
        assert!(done.success());
        dir
    };
    let answer = link.get(&format!("/items/{folder}/zip")).await;
    assert_eq!((answer.status, header(&answer, "content-type")), (200, "application/zip"));
    assert_eq!(header(&answer, "content-length"), answer.body.len().to_string());
    let dir = unpack(&answer.body);
    let read = |path: &str| fs::read(dir.path().join("Holiday").join(path)).unwrap();
    assert!(read("Åre/large.bin") == large && read("empty.txt").is_empty());
    assert_eq!(read("Notes.rtfd/Contents/a"), b"in it");
    let dir = unpack(&link.content(&package, "").await.body);
    assert_eq!(fs::read(dir.path().join("Notes.rtfd/Contents/a")).unwrap(), b"in it");
    // Part of a file, as for a film.
    let files = listed(link.get(&format!("/items/{inside}")).await.ok());
    let id = files["large.bin"].as_str().unwrap();
    let part = link.send("GET", &format!("/items/{id}/content"), &[("range", "bytes=4194300-4194310")], String::new()).await;
    assert_eq!((part.status, &part.body[..]), (206, &large[4194300..=4194310]));
    // Only a folder comes so.
    assert_eq!(link.get(&format!("/items/{id}/zip")).await.status, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn visitors_leave_room_for_others() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
    ann.allow(json!({ "on": true })).await.ok();
    let own = ann.space("My Files").await;
    let file = ann.put(&own, "a.txt", b"hello").await;
    let link = w.visitor(&ann.publish(&file, json!({})).await["address"]);
    // All places for downloads are taken, and this address has had its share.
    let mut held = vec![];
    for n in 0..4 {
        held.push(w.app.visitors.place("127.0.0.1").await.unwrap());
        for m in 0..2 {
            held.push(w.app.visitors.place(&format!("192.0.2.{}", n * 2 + m)).await.unwrap());
        }
    }
    let answer = link.get(&format!("/items/{file}/content")).await;
    assert_eq!((answer.status, answer.code()), (429, "too_many".into()));
    assert_eq!(&ann.get(&format!("/api/items/{file}/content")).await.body[..], b"hello");
    drop(held);
    // Each that ends gives its place back.
    for _ in 0..20 {
        assert_eq!(link.get(&format!("/items/{file}/content")).await.status, 200);
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    // Whoever asks too often is told, before anything is looked up.
    _ = w.app.visitors.ask("127.0.0.1", 600);
    for path in ["", &format!("/items/{file}/content")] {
        assert_eq!(link.get(path).await.status, 429);
    }
    assert_eq!(w.visitor(&json!("/s/never-was-one")).get("").await.status, 429);
    ann.get("/api/spaces").await.ok();
    // Nothing large is taken from someone who isn't signed in.
    let large = link.send("POST", "/password", &[], format!("{{\"password\":\"{}\"}}", "x".repeat(10_000))).await;
    assert_eq!(large.status, 413);
}

#[tokio::test(flavor = "multi_thread")]
async fn public_links_are_in_the_audit_log() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.browser("bob").await);
    ann.allow(json!({ "on": true })).await.ok();
    let own = bob.space("My Files").await;
    let folder = bob.folder(&own, "Holiday").await;
    let file = bob.put(&folder, "a.txt", b"hello").await;
    let made = bob.publish(&folder, json!({ "label": "For Dan", "password": "correct horse" })).await;
    let id = made["link"]["id"].as_str().unwrap().to_owned();
    let mut link = w.visitor(&made["address"]);
    w.visitor(&json!("/s/never-was-one")).get("").await;
    link.get("").await;
    for password in ["wrong horse", "wrong again", "correct horse"] {
        link.unlock(password).await;
    }
    for _ in 0..3 {
        link.get("").await.ok();
        assert_eq!(link.get(&format!("/items/{file}/content")).await.status, 200);
        assert_eq!(link.get(&format!("/items/{file}/content?inline=1")).await.status, 200);
    }
    assert_eq!(link.get(&format!("/items/{folder}/zip")).await.status, 200);
    bob.call("PATCH", &format!("/api/public-links/{id}"), json!({ "label": "For Cat", "renew": true })).await.ok();
    let shown = &bob.get("/api/public-links").await.ok()["links"][0];
    assert_eq!((&shown["opens"], &shown["downloads"]), (&json!(1), &json!(3)));
    bob.call("DELETE", &format!("/api/public-links/{id}"), json!({})).await.ok();
    audit::settle(&w.app, true).await;

    let all = log(&ann, "limit=500").await;
    let of = |kind: &str| all.iter().filter(|e| e["type"] == kind).collect::<Vec<_>>();
    let one = |kind: &str| of(kind)[0].clone();
    assert_eq!(one("set_public_links")["details"]["now"]["on"], true);
    let create = one("create_public_link");
    assert_eq!((&create["actor"]["name"], &create["item"]["path"], &create["details"]["label"]), (&json!("Bob"), &json!("My Files/Holiday"), &json!("For Dan")));
    assert_eq!(one("change_public_link")["details"]["address"], "new");
    assert_eq!(one("end_public_link")["details"]["downloads"], 3);
    // The first is there at once, and how often it came again when that is settled.
    for (kind, item, again) in [("open_public_link", &folder, 2), ("download", &file, 2), ("preview", &file, 2)] {
        let found: Vec<_> = of(kind).into_iter().filter(|e| e["from"]["via"] == "link" && e["item"]["id"] == **item).collect();
        assert_eq!(found.len(), 2, "{kind}");
        for e in &found {
            assert_eq!((&e["actor"]["kind"], &e["from"]["address"], &e["details"]["link"]), (&json!("unknown"), &json!("127.0.0.1"), &json!(id)));
        }
        assert_eq!(found[1]["details"]["again"], again, "{kind}");
    }
    assert_eq!(of("download").iter().filter(|e| e["from"]["via"] == "link" && e["item"]["id"] == *folder).count(), 1);
    let refused = of("public_link_refused");
    let reasons: Vec<_> = refused.iter().map(|e| (e["reason"].as_str().unwrap(), e["result"].as_str().unwrap())).collect();
    assert_eq!(reasons, [("unknown_link", "refused"), ("wrong_password", "refused"), ("wrong_password", "refused")]);
    assert_eq!(refused[2]["details"]["again"], 1);
    // Neither passwords nor addresses that open something are in it.
    let text = json!(all).to_string();
    assert!(!text.contains("horse") && !text.contains("wrong again") && !text.contains(&link.token) && !text.contains("never-was-one"));
}

#[tokio::test(flavor = "multi_thread")]
async fn links_end_when_their_maker_may_no_longer_come() {
    let w = World::new().await;
    let (ann, bob, cat) = (w.administrator("ann").await, w.browser("bob").await, w.browser("cat").await);
    ann.allow(json!({ "on": true })).await.ok();
    let mut links = vec![];
    for who in [&bob, &cat] {
        let own = who.space("My Files").await;
        let file = who.put(&own, "a.txt", b"hello").await;
        links.push(w.visitor(&who.publish(&file, json!({})).await["address"]));
    }
    // Bob is taken out of the group. The server hears that when it asks again.
    w.idp.people.lock().unwrap().get_mut("bob").unwrap().groups = vec!["strangers".into()];
    assert_eq!(links[0].get("").await.status, 200);
    w.an_hour_later().await;
    assert_eq!(links[0].get("").await.code(), "no_link");
    // Cat is removed here.
    let users = ann.get("/api/admin/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["name"] == "Cat").unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(links[1].get("").await.status, 200);
    ann.call("DELETE", &format!("/api/admin/users/{id}"), json!({})).await.ok();
    assert_eq!(links[1].get("").await.code(), "no_link");
    let ended = log(&ann, "limit=500").await.into_iter().filter(|e| e["type"] == "end_public_link");
    assert_eq!(ended.map(|e| e["reason"].clone()).collect::<Vec<_>>(), ["not_in_group", "person_removed"]);
}
