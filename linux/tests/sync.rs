//! Both sides, and all that can happen on them.

mod common;

use common::{Computer, Elsewhere, World, share};
use filer::item::Item;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};
use url::Url;

#[tokio::test(flavor = "multi_thread")]
async fn goes_both_ways() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.folder("Trip").await;
    there.write("Trip/plan.txt", "by train").await;
    there.write("empty", "").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    assert_eq!(a.read("Trip/plan.txt"), "by train");
    assert_eq!(a.read("empty"), "");

    fs::create_dir_all(a.at("Work/2026/empty")).unwrap();
    a.write("Work/2026/notes.md", "# Notes");
    a.write("Trip/plan.txt", "by boat");
    std::os::unix::fs::symlink("../elsewhere", a.at("Work/way")).unwrap();
    a.write("run.sh", "#!/bin/sh");
    fs::set_permissions(a.at("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let large: Vec<u8> = (0..9_500_000u32).map(|i| (i * 7 % 251) as u8).collect();
    a.write("large.bin", &large);
    a.sync_well().await;
    assert_eq!(a.tree(), there.tree().await);
    assert!(there.at("run.sh").await.executable);

    // A second computer gets the same, and what is done there comes here.
    let mut b = world.computer("Ann").await;
    b.sync_well().await;
    assert_eq!(b.tree(), a.tree());
    assert_eq!(fs::metadata(b.at("run.sh")).unwrap().permissions().mode() & 0o111, 0o111);
    let modified = |c: &Computer| fs::metadata(c.at("large.bin")).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(modified(&a).as_millis(), modified(&b).as_millis());
    b.write("Work/2026/notes.md", "# More notes");
    b.mv("Work", "Job");
    fs::remove_file(b.at("large.bin")).unwrap();
    fs::remove_dir_all(b.at("Trip")).unwrap();
    fs::remove_file(b.at("Job/way")).unwrap();
    std::os::unix::fs::symlink("other", b.at("Job/way")).unwrap();
    fs::set_permissions(b.at("run.sh"), fs::Permissions::from_mode(0o644)).unwrap();
    b.sync_well().await;
    a.sync_well().await;
    assert_eq!(a.tree(), b.tree());
    assert_eq!(a.tree(), there.tree().await);
    assert_eq!(a.read("Job/2026/notes.md"), "# More notes");
    assert!(!a.has("Trip") && !a.has("Work") && !a.has("large.bin"));
    assert_eq!(fs::metadata(a.at("run.sh")).unwrap().permissions().mode() & 0o111, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_file_stays_the_same_item() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    for name in ["one", "two", "three"] {
        a.write(name, name);
    }
    fs::create_dir(a.at("in")).unwrap();
    a.sync_well().await;
    let ids = [there.at("one").await.id, there.at("two").await.id, there.at("three").await.id, there.at("in").await.id];
    // Names go around, and one moves into a folder that is new and moved.
    a.mv("one", "t");
    a.mv("two", "one");
    a.mv("three", "two");
    a.mv("t", "three");
    a.mv("in", "out");
    fs::create_dir(a.at("in")).unwrap();
    a.mv("out", "in/deep");
    a.mv("one", "in/deep/one");
    a.sync_well().await;
    assert_eq!(a.tree(), there.tree().await);
    assert_eq!(there.at("three").await.id, ids[0]);
    assert_eq!(there.at("in/deep/one").await.id, ids[1]);
    assert_eq!(there.at("two").await.id, ids[2]);
    assert_eq!(there.at("in/deep").await.id, ids[3]);
    // The same the other way.
    let mut b = world.computer("Ann").await;
    b.sync_well().await;
    let inode = |c: &Computer, path: &str| std::os::unix::fs::MetadataExt::ino(&fs::metadata(c.at(path)).unwrap());
    let before = [inode(&b, "two"), inode(&b, "three")];
    there.mv("two", "t").await;
    there.mv("three", "two").await;
    there.mv("t", "three").await;
    there.mv("in/deep", "deep").await;
    there.mv("in", "deep/in").await;
    b.sync_well().await;
    assert_eq!([inode(&b, "three"), inode(&b, "two")], before);
    assert_eq!(b.tree(), there.tree().await);
    a.sync_well().await;
    assert_eq!(a.tree(), b.tree());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conflict_keeps_both() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    a.write("plan.txt", "first");
    a.write("same.txt", "first");
    a.sync_well().await;
    a.write("plan.txt", "from here");
    there.write("plan.txt", "from there").await;
    a.write("same.txt", "the same");
    there.write("same.txt", "the same").await;
    // Made on both sides.
    a.write("new.txt", "new here");
    there.write("new.txt", "new there").await;
    a.write("twin.txt", "twin");
    there.write("twin.txt", "twin").await;
    fs::create_dir(a.at("both")).unwrap();
    a.write("both/here", "h");
    there.folder("both").await;
    there.write("both/there", "t").await;
    a.sync_well().await;
    assert_eq!(a.read("plan.txt"), "from there");
    assert_eq!(a.read("new.txt"), "new there");
    let day = jiff::Zoned::now().date();
    assert_eq!(a.read(&format!("plan (Ann’s conflicted copy {day}).txt")), "from here");
    assert_eq!(a.read(&format!("new (Ann’s conflicted copy {day}).txt")), "new here");
    assert_eq!(a.tree().len(), 9, "{:?}", a.tree());
    assert_eq!(a.tree(), there.tree().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_beats_a_deletion() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    for folder in ["x", "y", "z"] {
        fs::create_dir_all(a.at(folder).join("sub")).unwrap();
        a.write(&format!("{folder}/1"), "1");
        a.write(&format!("{folder}/sub/2"), "2");
    }
    a.write("top", "1");
    a.sync_well().await;
    // Deleted there, changed here.
    there.remove("x").await;
    there.remove("top").await;
    a.write("x/sub/2", "changed");
    a.write("x/sub/new", "new");
    a.write("top", "changed");
    // Deleted here, changed there.
    fs::remove_dir_all(a.at("y")).unwrap();
    there.write("y/sub/2", "changed").await;
    there.write("y/sub/new", "new").await;
    // Deleted there, and not changed.
    there.remove("z").await;
    a.sync_well().await;
    let tree: Vec<_> = a.tree().into_iter().map(|(path, text)| format!("{path}={text}")).collect();
    let expected = [
        "top=changed", "x=/", "x/sub=/", "x/sub/2=changed", "x/sub/new=new", "y=/", "y/sub=/", "y/sub/2=changed", "y/sub/new=new",
    ];
    assert_eq!(tree, expected);
    assert_eq!(a.tree(), there.tree().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn many_deletions_wait() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    fs::create_dir_all(a.at("all/deep")).unwrap();
    for n in 0..25 {
        a.write(&format!("all/deep/{n}"), "x");
    }
    a.write("other", "x");
    a.sync_well().await;
    fs::remove_dir_all(a.at("all")).unwrap();
    a.write("other", "changed");
    let done = a.sync().await;
    assert_eq!(done.held, 25);
    assert!(there.find("all/deep/7").await.is_some());
    assert_eq!(there.read(&there.at("other").await).await, b"changed", "the rest goes on");
    filer::records::request(&a.records(), "put-back", 25).unwrap();
    a.sync_well().await;
    assert_eq!(a.read("all/deep/7"), "x");
    fs::remove_dir_all(a.at("all")).unwrap();
    assert_eq!(a.sync().await.held, 25);
    // A yes to 25 isn't one to 26.
    fs::remove_file(a.at("other")).unwrap();
    assert_eq!(a.sync().await.held, 26);
    filer::records::request(&a.records(), "delete", 25).unwrap();
    assert_eq!(a.sync().await.held, 26);
    assert!(there.find("all/deep/7").await.is_some());
    filer::records::request(&a.records(), "delete", 26).unwrap();
    a.sync_well().await;
    assert!(there.find("all").await.is_none());
}

/// The worst that could happen: everything seems to be gone, and isn't.
#[tokio::test(flavor = "multi_thread")]
async fn a_missing_folder_deletes_nothing() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    fs::create_dir(a.at("in")).unwrap();
    a.write("in/1", "1");
    a.write("2", "2");
    a.sync_well().await;
    let (root, away) = (a.home.path().join("Filer"), a.home.path().join("away"));
    fs::rename(&root, &away).unwrap();
    assert!(a.step().await.is_err());
    // An empty one in its place, as when a disk isn't mounted.
    fs::create_dir(&root).unwrap();
    assert!(a.step().await.is_err());
    fs::remove_dir(&root).unwrap();
    fs::rename(&away, &root).unwrap();
    // A folder that can't be read. The administrator can read everything.
    fs::set_permissions(a.at("in"), fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(a.at("in")).is_err() {
        let done = a.sync().await;
        assert_eq!(done.problems.len(), 1, "{done:?}");
    }
    fs::set_permissions(a.at("in"), fs::Permissions::from_mode(0o755)).unwrap();
    a.sync_well().await;
    // The whole space. It can't be deleted, so it comes back.
    fs::remove_dir_all(a.at("")).unwrap();
    a.sync_well().await;
    assert_eq!(a.tree().len(), 3);
    assert_eq!(a.tree(), there.tree().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_as_programs_do_them() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    a.write("doc", "1");
    a.sync_well().await;
    let id = there.at("doc").await.id;
    // To a new file that takes the place of the old one.
    a.write(".doc.swp", "x");
    a.write("doc.tmp", "2");
    a.mv("doc.tmp", "doc");
    a.sync_well().await;
    // The old one is moved away, and then deleted.
    a.mv("doc", "doc~");
    a.write("doc", "3");
    fs::remove_file(a.at("doc~")).unwrap();
    a.sync_well().await;
    // It is gone for a moment.
    fs::remove_file(a.at("doc")).unwrap();
    a.step().await.unwrap();
    a.write("doc", "4");
    a.sync_well().await;
    // Changed without a trace in its size or time.
    let time = fs::metadata(a.at("doc")).unwrap().modified().unwrap();
    a.write("doc", "5");
    fs::File::options().write(true).open(a.at("doc")).unwrap().set_modified(time).unwrap();
    a.sync_well().await;
    let item = there.at("doc").await;
    assert_eq!((&item.id, there.read(&item).await), (&id, b"5".to_vec()));
    assert_eq!(there.tree().await.len(), 1, "what only an editor needs stays here");
}

#[tokio::test(flavor = "multi_thread")]
async fn names_that_differ_only_here() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    if cfg!(target_os = "linux") {
        a.write("Readme", "1");
        a.sync_well().await;
        a.write("README", "2");
        let done = a.sync().await;
        assert_eq!((done.problems.len(), done.problems[0].path.as_str()), (1, "My Files/README"));
        assert_eq!(there.tree().await.len(), 1);
        fs::remove_file(a.at("Readme")).unwrap();
        a.sync_well().await;
        assert_eq!(there.read(&there.at("README").await).await, b"2");
        // The other form of the same letter.
        a.write("cafe\u{301}", "3");
        a.sync_well().await;
        assert_eq!(there.read(&there.at("caf\u{e9}").await).await, b"3");
        a.write("cafe\u{301}", "4");
        a.sync_well().await;
        assert!(a.has("cafe\u{301}") && !a.has("caf\u{e9}"));
        // Not text at all.
        use std::os::unix::ffi::OsStrExt;
        fs::write(a.at("").join(std::ffi::OsStr::from_bytes(b"\xff\xfe")), "x").unwrap();
        assert_eq!(a.sync().await.problems.len(), 1);
        fs::remove_file(a.at("").join(std::ffi::OsStr::from_bytes(b"\xff\xfe"))).unwrap();
        // Longer than a disk here can have it.
        there.write(&format!("{}.txt", "日".repeat(200)), "long").await;
        a.sync_well().await;
        let name = a.tree().into_keys().find(|name| name.starts_with('日')).unwrap();
        a.write(&name, "longer");
        a.sync_well().await;
        assert_eq!(there.read(&there.at(&format!("{}.txt", "日".repeat(200))).await).await, b"longer");
    }
}

/// Someone can still make what is theirs on the disk writable, and change it.
fn open_up(folder: &std::path::Path) {
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
}

fn mode(path: &std::path::Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o700
}

/// All that happens in a folder that may only be viewed is refused at once,
/// and what others do there still comes.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_may_only_be_viewed() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    for folder in ["Shared", "Shared/in", "Shared/in/deep", "Shared/team", "Other"] {
        ann.folder(folder).await;
    }
    for file in ["Shared/a", "Shared/in/b", "Shared/in/deep/c", "Shared/team/d"] {
        ann.write(file, "hers").await;
    }
    let mut b = world.computer("Bob").await;
    b.sync_well().await;
    let (folder, team) = (ann.at("Shared").await.id, ann.at("Shared/team").await.id);
    share(&ann, &folder, Some("viewer")).await;
    share(&ann, &team, Some("editor")).await;
    b.sync_well().await;
    let top = b.home.path().join("Filer/Shared");
    let modes = || ["", "in", "in/deep", "team"].map(|name| mode(&top.join(name)));
    assert_eq!(modes(), [0o500, 0o500, 0o500, 0o700]);
    fs::write(b.at("mine"), "his").unwrap();
    assert!(fs::write(top.join("new"), "x").is_err() && fs::create_dir(top.join("in/new")).is_err());
    assert!(fs::rename(b.at("mine"), top.join("a")).is_err(), "as programs save");
    assert!(fs::remove_file(top.join("in/b")).is_err() && fs::rename(top.join("a"), b.at("a")).is_err());
    fs::write(top.join("team/new"), "his").unwrap();
    b.sync_well().await;
    assert_eq!(ann.read(&ann.at("Shared/team/new").await).await, b"his");
    assert_eq!(b.sync().await.again, None, "it comes to rest");

    // Everything that can come from there, also several at once.
    ann.write("Shared/a", "later").await;
    ann.remove("Shared/in/deep/c").await;
    ann.folder("Shared/in/more").await;
    ann.mv("Shared/in/deep", "Shared/deep").await;
    for n in 0..20 {
        ann.write(&format!("Shared/in/more/{n}"), "x").await;
    }
    b.sync_well().await;
    assert_eq!(fs::read(top.join("a")).unwrap(), b"later");
    assert_eq!(fs::read_dir(top.join("in/more")).unwrap().count(), 20);
    assert!(!top.join("in/deep").exists() && fs::read_dir(top.join("deep")).unwrap().next().is_none());
    assert_eq!(["", "in", "in/more", "deep", "team"].map(|name| mode(&top.join(name))), [0o500, 0o500, 0o500, 0o500, 0o700]);

    // The role changes back and forth.
    share(&ann, &folder, Some("editor")).await;
    b.sync_well().await;
    assert_eq!(["", "in", "in/more"].map(|name| mode(&top.join(name))), [0o700; 3]);
    // This was new before he heard. He has to be able to take it out.
    fs::write(top.join("in/new"), "his").unwrap();
    share(&ann, &folder, Some("viewer")).await;
    let done = b.sync().await;
    assert_eq!(done.problems.len(), 1, "{done:?}");
    assert_eq!(["", "in", "in/more"].map(|name| mode(&top.join(name))), [0o500, 0o700, 0o500]);
    fs::rename(top.join("in/new"), b.at("new")).unwrap();
    b.sync_well().await;
    assert_eq!((mode(&top.join("in")), b.read("new")), (0o500, "his".into()));

    // One that he made read-only himself stays as he has it.
    fs::create_dir(b.at("own")).unwrap();
    b.sync_well().await;
    fs::set_permissions(b.at("own"), fs::Permissions::from_mode(0o555)).unwrap();
    b.sync_well().await;
    assert_eq!(mode(&b.at("own")), 0o500);
    open_up(&b.at("own"));

    // It all goes with the share, but for what he changed.
    share(&ann, &team, None).await;
    open_up(&top.join("in"));
    fs::remove_file(top.join("in/b")).unwrap();
    fs::write(top.join("in/b"), "his").unwrap();
    share(&ann, &folder, None).await;
    b.sync_well().await;
    assert!(!top.exists());
    assert_eq!(b.read("Recovered/Shared/in/b"), "his");
    assert_eq!((mode(&b.at("Recovered/Shared")), mode(&b.at("Recovered/Shared/in"))), (0o700, 0o700));
}

/// Stopped at any step, a viewed folder is read-only again afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_in_a_folder_that_may_only_be_viewed() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    ann.folder("Shared").await;
    ann.folder("Shared/in").await;
    ann.write("Shared/in/a", "0").await;
    let folder = ann.at("Shared").await.id;
    let mut b = world.computer("Bob").await;
    b.sync_well().await;
    share(&ann, &folder, Some("viewer")).await;
    b.sync_well().await;
    let top = b.home.path().join("Filer/Shared");
    for steps in 0..200 {
        ann.write("Shared/in/a", format!("{steps}")).await;
        ann.write(&format!("Shared/in/{steps}"), "x").await;
        b.start(filer::server::Fuse::after(steps));
        let done = b.step().await.is_ok();
        // As if it was killed while something was changing.
        open_up(&top.join("in"));
        b.start(filer::server::Fuse::default());
        b.sync_well().await;
        assert_eq!(fs::read(top.join("in/a")).unwrap(), format!("{steps}").as_bytes());
        assert_eq!((mode(&top), mode(&top.join("in")), mode(&top.join("in/a"))), (0o500, 0o500, 0o400), "after {steps} steps");
        if done {
            assert!(steps > 5, "nothing was stopped");
            share(&ann, &folder, None).await;
            b.sync_well().await;
            assert!(!top.exists());
            return;
        }
    }
    panic!("it never ends");
}

/// Programs save in one without looking at the folder, so its files are
/// read-only too.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_that_may_only_be_viewed() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    let (mut a, mut b) = (world.computer("Ann").await, world.computer("Bob").await);
    a.sync_well().await;
    b.sync_well().await;
    fs::create_dir_all(a.at("Shared/Talk.key/Data")).unwrap();
    a.write("Shared/Talk.key/index", "hers");
    a.write("Shared/Talk.key/Data/run", "x");
    fs::set_permissions(a.at("Shared/Talk.key/Data/run"), fs::Permissions::from_mode(0o755)).unwrap();
    a.sync_well().await;
    let folder = ann.at("Shared").await.id;
    share(&ann, &folder, Some("viewer")).await;
    b.sync_well().await;
    let talk = b.home.path().join("Filer/Shared/Talk.key");
    let modes = || (mode(&talk.join("index")), mode(&talk.join("Data/run")), mode(&talk.join("Data")));
    assert_eq!(modes(), (0o400, 0o500, 0o700));
    // Changed all the same.
    fs::remove_file(talk.join("index")).unwrap();
    fs::write(talk.join("index"), "his").unwrap();
    let done = b.sync().await;
    assert!(done.problems.is_empty() && done.recovered.len() == 1, "{done:?}");
    assert_eq!((b.read("Recovered/Talk.key/index"), fs::read(talk.join("index")).unwrap()), ("his".into(), b"hers".to_vec()));
    assert_eq!((mode(&b.at("Recovered/Talk.key/Data/run")), modes()), (0o700, (0o400, 0o500, 0o700)));
    // Out of there it is his.
    open_up(talk.parent().unwrap());
    fs::rename(&talk, b.at("Mine.key")).unwrap();
    b.sync_well().await;
    assert_eq!((mode(&b.at("Mine.key/index")), modes()), (0o600, (0o400, 0o500, 0o700)));
    // The files follow the role, and nothing is sent for that.
    let rev = ann.at("Shared/Talk.key").await.content_rev;
    share(&ann, &folder, Some("editor")).await;
    b.sync_well().await;
    assert_eq!(modes(), (0o600, 0o700, 0o700));
    share(&ann, &folder, Some("viewer")).await;
    b.sync_well().await;
    assert_eq!((modes(), ann.at("Shared/Talk.key").await.content_rev), ((0o400, 0o500, 0o700), rev));
    a.write("Shared/Talk.key/index", "later");
    a.sync_well().await;
    b.sync_well().await;
    assert_eq!((fs::read(talk.join("index")).unwrap(), modes()), (b"later".to_vec(), (0o400, 0o500, 0o700)));
    share(&ann, &folder, Some("editor")).await;
    b.sync_well().await;
    fs::write(talk.join("index"), "both").unwrap();
    b.sync_well().await;
    a.sync_well().await;
    assert_eq!(a.read("Shared/Talk.key/index"), "both");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_may_only_be_viewed() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    ann.folder("Shared").await;
    ann.write("Shared/a", "hers").await;
    let mut b = world.computer("Bob").await;
    b.sync_well().await;
    grant(&ann, "Shared", "Bob", Some("viewer")).await;
    b.sync_well().await;
    let at = |b: &Computer, path: &str| b.home.path().join("Filer/Shared").join(path);
    assert_eq!(fs::read(at(&b, "a")).unwrap(), b"hers");
    assert_eq!(fs::metadata(at(&b, "a")).unwrap().permissions().mode() & 0o222, 0);
    // Changed all the same: it goes where it is his.
    open_up(&at(&b, ""));
    fs::remove_file(at(&b, "a")).unwrap();
    fs::write(at(&b, "a"), "his").unwrap();
    // A program that writes into the file leaves it read-only.
    fs::set_permissions(at(&b, "a"), fs::Permissions::from_mode(0o444)).unwrap();
    let done = b.sync().await;
    assert_eq!(fs::read(at(&b, "a")).unwrap(), b"hers");
    assert_eq!(b.read("Recovered/a"), "his");
    let can_write = |path: std::path::PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o200 != 0;
    assert!(can_write(b.at("Recovered/a")) && !can_write(at(&b, "a")));
    // It is no problem, but `filer status` says so for as long as it is there.
    assert!(done.problems.is_empty());
    let told = |done: &filer::sync::Outcome| done.recovered.iter().map(|r| (r.path.clone(), r.why.clone())).collect::<Vec<_>>();
    assert_eq!(told(&done), [("My Files/Recovered/a".to_owned(), "You may only view “Shared”. This is your version.".to_owned())]);
    assert_eq!(told(&b.sync().await).len(), 1);
    fs::rename(b.at("Recovered/a"), b.at("Recovered/kept")).unwrap();
    assert!(told(&b.sync().await).is_empty());
    // Deleted or moved: it comes back.
    open_up(&at(&b, ""));
    fs::remove_file(at(&b, "a")).unwrap();
    b.sync_well().await;
    assert_eq!(fs::read(at(&b, "a")).unwrap(), b"hers");
    open_up(&at(&b, ""));
    fs::rename(at(&b, "a"), b.at("mine")).unwrap();
    b.sync_well().await;
    assert_eq!((fs::read(at(&b, "a")).unwrap(), b.read("mine")), (b"hers".to_vec(), "hers".to_owned()));
    assert!(can_write(b.at("mine")) && !can_write(at(&b, "a")), "a copy is his");
    grant(&ann, "Shared", "Bob", Some("editor")).await;
    b.sync_well().await;
    fs::write(at(&b, "a"), "both").unwrap();
    fs::write(at(&b, "b"), "new").unwrap();
    b.sync_well().await;
    assert_eq!(ann.read(&ann.at("Shared/a").await).await, b"both");
    // Shared no more. What he had not sent stays with him.
    fs::write(at(&b, "b"), "unsent").unwrap();
    grant(&ann, "Shared", "Bob", None).await;
    let done = b.sync().await;
    assert!(done.problems.is_empty() && told(&done)[0].1.starts_with("Its folder is gone"));
    assert!(!b.home.path().join("Filer/Shared").exists());
    assert_eq!(b.read("Recovered/Shared/b"), "unsent");
    assert!(!b.has("Recovered/Shared/a"));
}

async fn grant(owner: &Elsewhere, path: &str, who: &str, role: Option<&str>) {
    let folder = owner.at(path).await.id;
    let people: serde_json::Value = owner.server.get("/api/people", &[("q", who)]).await.unwrap();
    let mut to = people[0].clone();
    to["role"] = serde_json::json!(role);
    owner.server.call::<serde_json::Value>(hyper::Method::PUT, &format!("/api/items/{folder}/sharing"), &to).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retained_share_moves_out_before_its_parent_is_removed() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    let mut bob = world.computer("Bob").await;
    ann.folder("Outer").await;
    ann.folder("Outer/Inner").await;
    ann.write("Outer/Inner/file", "original").await;
    for path in ["Outer", "Outer/Inner"] {
        grant(&ann, path, "Bob", Some("editor")).await;
        bob.sync_well().await;
    }
    let root = bob.home.path().join("Filer");
    let file = root.join("Outer/Inner/file");
    // With no local edits the same file moves out and back without a copy.
    grant(&ann, "Outer", "Bob", None).await;
    bob.sync_well().await;
    assert_eq!(fs::read(root.join("Inner/file")).unwrap(), b"original");
    assert!(!bob.has("Recovered") && !root.join("Outer").exists());
    grant(&ann, "Outer", "Bob", Some("editor")).await;
    bob.sync_well().await;
    assert!(file.exists() && !root.join("Inner").exists());

    // Only the new file in the lost parent should need recovery.
    fs::write(&file, "unsent").unwrap();
    fs::write(root.join("Outer/new"), "local").unwrap();
    grant(&ann, "Outer", "Bob", None).await;
    bob.sync_well().await;
    assert!(!root.join("Outer").exists());
    assert!(!bob.has("Recovered/Outer/Inner"));
    assert_eq!(bob.read("Recovered/Outer/new"), "local");
    assert_eq!(fs::read(root.join("Inner/file")).unwrap(), b"unsent");
    assert_eq!(ann.read(&ann.at("Outer/Inner/file").await).await, b"unsent");
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_skips_shared_folders_and_files() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    let bob = world.elsewhere("Bob").await;
    let mut b = world.computer("Bob").await;
    bob.folder("Recovered").await;
    bob.write("Recovered 2", "occupied").await;
    grant(&bob, "Recovered", "Ann", Some("viewer")).await;
    ann.folder("Shared").await;
    grant(&ann, "Shared", "Bob", Some("editor")).await;
    b.sync_well().await;
    fs::write(b.home.path().join("Filer/Shared/new"), "local").unwrap();
    grant(&ann, "Shared", "Bob", None).await;
    b.sync_well().await;
    assert!(bob.find("Recovered/Shared").await.is_none());
    assert_eq!(b.read("Recovered 3/Shared/new"), "local");
    assert!(!bob.at("Recovered 3").await.shared);
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_uses_the_private_folder_of_another_device() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    let bob = world.elsewhere("Bob").await;
    let mut b = world.computer("Bob").await;
    ann.folder("Shared").await;
    grant(&ann, "Shared", "Bob", Some("editor")).await;
    b.sync_well().await;
    fs::write(b.home.path().join("Filer/Shared/new"), "from here").unwrap();
    grant(&ann, "Shared", "Bob", None).await;
    // His Mac recovered something first, in other letters and with this name.
    for path in ["recovered", "recovered/Shared"] {
        bob.folder(path).await;
    }
    bob.write("recovered/Shared/new", "from the Mac").await;
    b.sync_well().await;
    assert_eq!(b.tree(), bob.tree().await);
    // Not every disk tells capitals apart, so the names are compared.
    assert!(!b.tree().contains_key("Recovered") && !b.has("Recovered 2"));
    let mut texts: Vec<_> = b.tree().into_iter().filter(|(path, _)| path.contains("/new")).map(|(_, text)| text).collect();
    texts.sort();
    assert_eq!(texts, ["from here", "from the Mac"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_moved_into_a_lost_folder_does_not_hold_it() {
    let world = World::new().await;
    let ann = world.elsewhere("Ann").await;
    let bob = world.elsewhere("Bob").await;
    let mut b = world.computer("Bob").await;
    for path in ["Shared", "Shared/Inner"] {
        ann.folder(path).await;
        grant(&ann, path, "Bob", Some("editor")).await;
    }
    ann.write("Shared/Inner/file", "hers").await;
    bob.folder("Old").await;
    bob.write("one", "his first").await;
    bob.write("two", "his second").await;
    b.sync_well().await;
    // Not sent yet when one folder is shared no more and the other is deleted.
    let root = b.home.path().join("Filer");
    fs::rename(b.at("one"), root.join("Shared/one")).unwrap();
    fs::write(root.join("Shared/new"), "unsent").unwrap();
    b.mv("two", "Old/two");
    b.write("Old/new", "unsent too");
    grant(&ann, "Shared", "Bob", None).await;
    bob.remove("Old").await;
    b.sync_well().await;
    assert!(!root.join("Shared").exists());
    assert_eq!(fs::read(root.join("Inner/file")).unwrap(), b"hers");
    assert_eq!((b.read("Recovered/Shared/one"), b.read("Recovered/Shared/new")), ("his first".into(), "unsent".into()));
    assert!(!b.has("Recovered/Shared/Inner"));
    assert_eq!((b.read("Old/two"), b.read("Old/new")), ("his second".into(), "unsent too".into()));
    assert_eq!(b.tree(), bob.tree().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn packages_change_as_a_whole() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let (mut a, mut b) = (world.computer("Ann").await, world.computer("Ann").await);
    a.sync_well().await;
    b.sync_well().await;
    fs::create_dir_all(a.at("Talk.key/Data")).unwrap();
    a.write("Talk.key/index", "1");
    a.write("Talk.key/Data/picture", vec![7; 5_000_000]);
    a.sync_well().await;
    assert_eq!(there.at("Talk.key").await.kind, filer::item::Kind::Package);
    b.sync_well().await;
    assert_eq!(b.read("Talk.key/index"), "1");
    assert_eq!(b.read("Talk.key/Data/picture"), a.read("Talk.key/Data/picture"));
    b.write("Talk.key/index", "2");
    fs::create_dir(b.at("Talk.key/New")).unwrap();
    b.sync_well().await;
    a.sync_well().await;
    assert_eq!(a.read("Talk.key/index"), "2");
    assert!(a.at("Talk.key/New").is_dir());
    // On both sides at once.
    a.write("Talk.key/index", "a");
    b.write("Talk.key/index", "b");
    a.sync_well().await;
    b.sync_well().await;
    a.sync_well().await;
    let day = jiff::Zoned::now().date();
    for c in [&a, &b] {
        assert_eq!(c.read("Talk.key/index"), "a");
        assert_eq!(c.read(&format!("Talk (Ann’s conflicted copy {day}).key/index")), "b");
    }
    fs::remove_dir_all(a.at("Talk.key")).unwrap();
    a.sync_well().await;
    b.sync_well().await;
    assert_eq!(b.tree().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_server_gets_back_what_it_lost() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    for name in ["same", "older", "both", "gone"] {
        a.write(name, "1");
    }
    a.sync_well().await;
    let backup = world.back_up();
    fs::create_dir(a.at("in")).unwrap();
    for name in ["older", "both", "lost", "in/lost"] {
        a.write(name, "2");
    }
    fs::remove_file(a.at("gone")).unwrap();
    a.sync_well().await;
    let world = world.restored(&backup).await;
    // It says so until someone signs in again, and takes nothing away here.
    a.server.address = Url::parse(&world.base).unwrap();
    a.start(Default::default());
    let before = a.tree();
    assert!(a.step().await.is_err_and(|e| e.is(filer::error::SIGN_IN_AGAIN)));
    assert_eq!(a.tree(), before);
    let is_own = async |who: &str| filer::records::are_of(&a.records(), &world.server(who).await.own_space().await.unwrap()).unwrap();
    assert_eq!((is_own("Ann").await, is_own("Bob").await), (true, false));
    a.server = world.server("Ann").await;
    // Someone goes on from what the server has now.
    let there = Elsewhere { server: a.server.clone(), mine: there.mine };
    assert_eq!(there.tree().await.len(), 4);
    there.write("both", "3").await;
    a.start(Default::default());
    a.sync_well().await;
    let day = jiff::Zoned::now().date();
    let tree: Vec<_> = a.tree().into_iter().map(|(path, text)| format!("{path}={text}")).collect();
    let copy = format!("both (Ann’s conflicted copy {day})=2");
    assert_eq!(tree, ["both=3", &copy, "gone=1", "in=/", "in/lost=2", "lost=2", "older=2", "same=1"]);
    assert_eq!(a.tree(), there.tree().await);
}

/// A program that has a file open doesn't notice that it was replaced, and
/// writes on into the old one.
#[tokio::test(flavor = "multi_thread")]
async fn late_writes_are_kept() {
    use std::io::Write;
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    a.write("log", "1");
    a.sync_well().await;
    if cfg!(target_os = "linux") {
        // As long as it is open to write, it isn't replaced at all.
        let mut writer = fs::OpenOptions::new().append(true).open(a.at("log")).unwrap();
        there.write("log", "there").await;
        let done = a.step().await.unwrap();
        assert!(done.again.is_some());
        assert_eq!(a.read("log"), "1");
        writer.write_all(b"2").unwrap();
        drop(writer);
        a.sync_well().await;
        assert_eq!(a.read("log"), "there");
        assert_eq!(a.tree().len(), 2, "both are kept");
    }
    // Written to after it went aside.
    a.settings.aside = std::time::Duration::from_millis(400);
    a.start(Default::default());
    there.write("log", "there again").await;
    a.step().await.unwrap();
    assert_eq!(a.read("log"), "there again");
    let aside = a.home.path().join("Filer/.filer/aside");
    let old = fs::read_dir(&aside).unwrap().next().unwrap().unwrap().path();
    fs::OpenOptions::new().append(true).open(old).unwrap().write_all(b" and late").unwrap();
    a.sync_well().await;
    let late = a.tree().into_iter().filter(|(path, text)| path.starts_with("log (Ann’s") && text.ends_with(" and late")).count();
    assert_eq!(late, 1, "{:?}", a.tree());
    assert_eq!(a.tree(), there.tree().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn links_lead_nowhere() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    let outside = a.home.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "s").unwrap();
    // A folder that becomes a link to somewhere else.
    fs::create_dir(a.at("in")).unwrap();
    a.write("in/secret", "mine");
    a.sync_well().await;
    fs::remove_dir_all(a.at("in")).unwrap();
    std::os::unix::fs::symlink(&outside, a.at("in")).unwrap();
    a.sync_well().await;
    assert_eq!(there.at("in").await.kind, filer::item::Kind::Link);
    assert_eq!(fs::read(outside.join("secret")).unwrap(), b"s");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert!(Path::new(&there.at("in").await.target.unwrap()).is_absolute());
}

/// Deleted here, while someone moved it away and put another in its place.
#[tokio::test(flavor = "multi_thread")]
async fn deletes_what_another_has_replaced() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.folder("To").await;
    there.write("To/one", "one").await;
    there.write("two", "two").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    there.mv("To/one", "moved").await;
    there.mv("two", "To/one").await;
    fs::remove_file(a.at("To/one")).unwrap();
    a.sync_well().await;
    assert_eq!(a.read("To/one"), "two");
    assert_eq!(a.tree(), there.tree().await);
    assert_eq!(a.tree().len(), 2, "{:?}", a.tree());
}

/// A new folder here has the name that the file in it was given elsewhere.
#[tokio::test(flavor = "multi_thread")]
async fn moves_into_a_folder_that_has_its_new_name() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.write("file", "file").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    there.mv("file", "plan").await;
    fs::create_dir(a.at("plan")).unwrap();
    a.mv("file", "plan/file");
    a.sync_well().await;
    assert_eq!(a.read("plan/file"), "file");
    assert_eq!(a.tree(), there.tree().await);
}

/// The same the other way round, and one folder deeper.
#[tokio::test(flavor = "multi_thread")]
async fn follows_into_a_folder_that_has_its_old_name() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.write("plan", "file").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    there.mv("plan", "aside").await;
    there.folder("plan").await;
    there.folder("plan/deep").await;
    there.mv("aside", "plan/deep/file").await;
    a.sync_well().await;
    assert_eq!(a.read("plan/deep/file"), "file");
    assert_eq!(a.tree(), there.tree().await);
}

/// Moved here, and given another name there that is taken where it goes.
#[tokio::test(flavor = "multi_thread")]
async fn keeps_its_name_where_the_new_one_is_taken() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.folder("From").await;
    there.folder("To").await;
    there.write("plan", "plan").await;
    there.write("To/new", "another").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    there.mv("plan", "From/new").await;
    a.mv("plan", "To/plan");
    a.sync_well().await;
    assert_eq!((a.read("To/plan"), a.read("To/new")), ("plan".into(), "another".into()));
    assert_eq!(a.tree(), there.tree().await);
}

/// The server only takes a deletion of what was seen. One that is refused is
/// looked at anew.
#[tokio::test(flavor = "multi_thread")]
async fn deletes_only_what_it_has_seen() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    a.write("old", "old");
    std::os::unix::fs::symlink("one", a.at("link")).unwrap();
    a.sync_well().await;
    {
        // As if someone had changed both in the last moment.
        let mut records = a.engine.as_ref().unwrap().work.records();
        let seen: Vec<_> = records.items.values().filter(|item| ["old", "link"].contains(&item.name.as_str())).map(|item| Item::clone(item)).collect();
        assert_eq!(seen.len(), 2);
        records.learn(seen.into_iter().map(|item| Item { meta_rev: item.meta_rev - 1, ..item }).collect(), &[], &[], None).unwrap();
    }
    fs::remove_file(a.at("old")).unwrap();
    fs::remove_file(a.at("link")).unwrap();
    std::os::unix::fs::symlink("two", a.at("link")).unwrap();
    a.sync_well().await;
    assert!(there.find("old").await.is_none());
    assert_eq!(there.at("link").await.target.as_deref(), Some("two"));
}

/// Renamed here and moved there, to where the new name is taken.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_counts_more_than_a_new_name() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.folder("From").await;
    there.folder("To").await;
    there.write("From/plan", "plan").await;
    there.write("To/new", "another").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    there.mv("From/plan", "To/plan").await;
    a.mv("From/plan", "From/new");
    a.sync_well().await;
    assert_eq!((a.read("To/plan"), a.read("To/new")), ("plan".into(), "another".into()));
    assert_eq!(a.tree(), there.tree().await);
}

/// Each goes into the other, on two sides at once. Neither may vanish.
#[tokio::test(flavor = "multi_thread")]
async fn two_folders_that_go_into_each_other() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    fs::create_dir_all(a.at("Red/deep")).unwrap();
    fs::create_dir_all(a.at("Blue/deep")).unwrap();
    a.write("Red/deep/red", "red");
    a.write("Blue/deep/blue", "blue");
    a.sync_well().await;
    there.mv("Red", "Blue/deep/Red").await;
    a.mv("Blue", "Red/deep/Blue");
    a.write("Red/deep/new", "new");
    a.sync_well().await;
    let tree = there.tree().await;
    assert_eq!(a.tree(), tree);
    let expected = [("Blue/deep/blue", "blue"), ("Blue/deep/Red/deep/red", "red"), ("Blue/deep/Red/deep/new", "new")];
    assert!(expected.iter().all(|(path, text)| tree.get(*path).is_some_and(|found| found == text)), "{tree:#?}");
}
