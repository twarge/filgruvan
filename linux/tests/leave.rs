//! What stays on a computer that is signed out.

mod common;

use common::{Computer, World};
use filer::{leave::leave, server::Fuse};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn texts(root: &Path) -> Vec<(PathBuf, String)> {
    let mut found = vec![];
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(texts(&path));
        } else {
            found.push((path.clone(), String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned()));
        }
    }
    found.sort();
    found
}

fn left(a: &Computer) -> Vec<String> {
    texts(a.home.path()).into_iter().filter(|(path, _)| !path.to_string_lossy().contains("records.db") && !path.ends_with("id")).map(|(_, text)| text).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_stays_if_the_server_has_it_all() {
    let world = World::new().await;
    let mut a = world.computer("Ann").await;
    fs::create_dir_all(a.at("Trip/empty")).unwrap();
    a.write("Trip/plan.txt", "by train");
    a.sync_well().await;
    assert_eq!(leave(a.engine.as_mut().unwrap()).await.unwrap(), None);
    assert!(!a.home.path().join("Filer").exists());
    assert_eq!(world.elsewhere("Ann").await.tree().await.len(), 3, "on the server it is all there");
}

async fn with_unsent(world: &World) -> Computer {
    let mut a = world.computer("Ann").await;
    fs::create_dir_all(a.at("Trip")).unwrap();
    fs::create_dir_all(a.at("Done")).unwrap();
    a.write("Trip/plan.txt", "by train");
    a.write("Done/old.txt", "sent");
    a.write("sent.txt", "sent too");
    fs::hard_link(a.at("sent.txt"), a.at("Done/same.txt")).unwrap();
    a.sync_well().await;
    a.write("Trip/plan.txt", "by boat");
    a.write("Trip/new.txt", "never sent");
    a.write("half.tmp", "stays here only");
    a
}

const UNSENT: [&str; 3] = ["by boat", "never sent", "stays here only"];

#[tokio::test(flavor = "multi_thread")]
async fn what_was_never_sent_stays() {
    let world = World::new().await;
    let mut a = with_unsent(&world).await;
    let place = leave(a.engine.as_mut().unwrap()).await.unwrap().unwrap();
    assert!(place.file_name().unwrap().to_string_lossy().starts_with("Filer - Not Sent 20"), "{place:?}");
    let mut found: Vec<_> = texts(&place).into_iter().map(|(_, text)| text).collect();
    found.sort();
    assert_eq!(found, UNSENT);
    assert!(!place.join("My Files/Done").exists() && !place.join(".filer").exists());
}

/// Stopped anywhere, it goes on the next time, and never takes too much.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_while_leaving() {
    let world = World::new().await;
    for steps in 0..200 {
        let mut a = with_unsent(&world).await;
        a.start(Fuse::after(steps));
        let done = leave(a.engine.as_mut().unwrap()).await.is_ok();
        let now = left(&a);
        assert!(UNSENT.iter().all(|text| now.iter().any(|found| found == text)), "after {steps} steps: {now:?}");
        if done {
            assert!(steps > 5, "nothing was stopped");
            return;
        }
        a.start(Fuse::default());
        leave(a.engine.as_mut().unwrap()).await.unwrap().unwrap();
        let mut now = left(&a);
        now.sort();
        assert_eq!(now, UNSENT, "after {steps} steps");
        // The next one begins with nothing on the server.
        for name in ["Trip", "Done", "sent.txt"] {
            world.elsewhere("Ann").await.remove(name).await;
        }
    }
    panic!("it never ends");
}
