//! Whatever happens in between, nobody's work may be lost.
//!
//! Every text that is written here is written only once. So at the end it can
//! be told of each whether it still should be there: it should, unless someone
//! who had it before them wrote something else in its place, or deleted it.

mod common;

use common::{Computer, Dice, Line, World};
use filer::server::Fuse;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::{Arc, Mutex},
    time::Duration,
};

fn texts(tree: &BTreeMap<String, String>) -> BTreeSet<String> {
    tree.values().flat_map(|text| text.split_whitespace()).filter(|word| word.starts_with("text-")).map(str::to_owned).collect()
}

/// All texts here, also in packages, and how often each is there.
fn all_texts(computer: &Computer) -> BTreeMap<String, usize> {
    fn add(at: &std::path::Path, all: &mut BTreeMap<String, usize>) {
        for entry in fs::read_dir(at).into_iter().flatten().flatten() {
            if entry.file_type().unwrap().is_dir() {
                add(&entry.path(), all);
            } else if let Ok(text) = fs::read_to_string(entry.path()) {
                for word in text.split_whitespace().filter(|word| word.starts_with("text-")) {
                    *all.entry(word.to_owned()).or_default() += 1;
                }
            }
        }
    }
    let mut all = BTreeMap::new();
    add(&computer.at(""), &mut all);
    all
}

/// Syncs all until they have the same.
async fn agree(computers: &mut [Computer], log: &[String]) {
    for _ in 0..6 {
        for (who, computer) in computers.iter_mut().enumerate() {
            tracing::info!("at last: sync {who}");
            let done = computer.sync().await;
            assert!(done.problems.is_empty(), "{done:?}\n{}\n{}", log.join("\n"), computer.dump());
        }
        // The trees don't say what is in a package.
        if computers.windows(2).all(|pair| pair[0].tree() == pair[1].tree() && all_texts(&pair[0]) == all_texts(&pair[1])) {
            return;
        }
    }
    let both = computers.iter().map(|c| format!("{:#?}\n{}", c.tree(), c.dump())).collect::<String>();
    panic!("they don’t come to the same:\n{}\n{both}", log.join("\n"));
}

/// Does the same work again and again, and stops it one step later each time.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_at_every_step() {
    // Four at once, as this takes a while.
    let mut running = tokio::task::JoinSet::new();
    (0..4).for_each(|first| _ = running.spawn(stopped_at(first)));
    let steps = running.join_all().await;
    assert!(steps.iter().all(|steps| *steps > 40), "only {steps:?} steps");
}

/// It never heard that its save arrived, and someone has saved since.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_never_came() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    let mut overtaken = 0;
    for steps in 0.. {
        let name = format!("doc{steps}");
        a.write(&name, "first");
        a.sync_well().await;
        a.write(&name, "mine");
        let fuse = Fuse::after(steps);
        a.start(fuse.clone());
        let done = loop {
            match a.step().await {
                Ok(done) if done.again.is_some_and(|again| again < Duration::from_secs(1)) => tokio::time::sleep(Duration::from_millis(10)).await,
                done => break done,
            }
        };
        let arrived = there.read(&there.at(&name).await).await == b"mine";
        if arrived {
            overtaken += usize::from(done.is_err());
            there.write(&name, "theirs").await;
        }
        a.start(Fuse::default());
        a.sync_well().await;
        assert_eq!(a.read(&name), if arrived { "theirs" } else { "mine" }, "after {steps} steps");
        assert_eq!(a.tree(), there.tree().await, "after {steps} steps");
        assert_eq!(a.tree().len() as i64, steps + 1, "nothing was in conflict: {:?}", a.tree());
        if arrived && !fuse.has_blown() {
            break;
        }
    }
    assert!(overtaken > 0);
}

/// A save that never got through, of a file that others changed since. It is
/// out of date, and not to be finished.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_save_stays_unfinished() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    for steps in 0.. {
        let (name, away) = (format!("doc{steps}"), format!("away{steps}"));
        a.write(&name, "first");
        a.sync_well().await;
        let item = there.at(&name).await;
        a.write(&name, "old");
        let fuse = Fuse::after(steps);
        a.start(fuse.clone());
        while let Ok(done) = a.step().await
            && done.again.is_some_and(|again| again < Duration::from_secs(1))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // It becomes another file here, so this one is deleted. Someone else
        // saves it, and so it comes back.
        fs::rename(a.at(&name), a.at("~$t")).unwrap();
        fs::copy(a.at("~$t"), a.at(&away)).unwrap();
        fs::remove_file(a.at("~$t")).unwrap();
        a.start(Fuse::default());
        a.sync_well().await;
        for text in ["newer", "old", "newest"] {
            let sent = there.server.begin(text.len() as u64).await.unwrap();
            there.server.send_part(&sent, 0, text.into()).await.unwrap();
            let now = there.server.item(&item.id).await.unwrap();
            there.server.commit(&sent, &json!({ "item": item.id, "base": now.content_rev })).await.unwrap();
            a.sync_well().await;
            assert_eq!(a.read(&name), text, "after {steps} steps");
            assert_eq!(there.read(&there.at(&name).await).await, text.as_bytes(), "after {steps} steps");
        }
        assert_eq!(a.tree().len() as i64, 2 * (steps + 1), "{:?}", a.tree());
        if !fuse.has_blown() {
            assert!(steps > 5);
            break;
        }
    }
}

/// What is deleted, and here again after a crash: one was moved over another
/// and then on, and a file and a folder were moved out and back in. They could
/// be taken for what the server has just been told to delete.
#[tokio::test(flavor = "multi_thread")]
async fn deleted_and_here_again() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    let outside = a.home.path().join("outside");
    fs::create_dir(&outside).unwrap();
    for steps in 0.. {
        let p = |name: &str| format!("run{steps}/{name}");
        fs::create_dir_all(a.at(&p("in"))).unwrap();
        fs::create_dir(a.at(&p("folder"))).unwrap();
        for name in ["in/one", "two", "back", "folder/x"] {
            a.write(&p(name), p(name));
        }
        a.sync_well().await;
        a.mv(&p("in/one"), &p("two"));
        fs::rename(a.at(&p("back")), outside.join("back")).unwrap();
        fs::rename(a.at(&p("folder")), outside.join("folder")).unwrap();
        let fuse = Fuse::after(steps);
        a.start(fuse.clone());
        while let Ok(done) = a.step().await
            && done.again.is_some_and(|again| again < Duration::from_secs(1))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        a.mv(&p("two"), &p("in/three"));
        fs::rename(outside.join("back"), a.at(&p("back"))).unwrap();
        fs::rename(outside.join("folder"), a.at(&p("folder"))).unwrap();
        a.start(Fuse::default());
        a.sync_well().await;
        for (name, text) in [("in/three", "in/one"), ("back", "back"), ("folder/x", "folder/x")] {
            assert!(a.has(&p(name)), "after {steps} steps {name} is gone: {:?}", a.tree());
            assert_eq!(a.read(&p(name)), p(text), "after {steps} steps");
        }
        assert_eq!(a.tree(), there.tree().await, "after {steps} steps");
        if !fuse.has_blown() {
            assert!(steps > 5);
            break;
        }
    }
}

async fn stopped_at(first: i64) -> i64 {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    let mut a = world.computer("Ann").await;
    a.sync_well().await;
    for steps in (first..).step_by(4) {
        let n = |what: &str| format!("text-{what}-{steps}");
        // The start: a folder with some things in it that both sides have.
        let dir = format!("run{steps}");
        let p = |name: &str| format!("{dir}/{name}");
        fs::create_dir_all(a.at(&p("moved"))).unwrap();
        fs::create_dir_all(a.at(&p("gone"))).unwrap();
        for name in ["mine", "theirs", "both", "delete", "moved/x", "gone/x", "removed"] {
            a.write(&p(name), n("old"));
        }
        a.start(Fuse::default());
        a.sync_well().await;
        // Changes of all kinds, on both sides.
        a.write(&p("mine"), n("mine"));
        there.write(&p("theirs"), n("theirs")).await;
        a.write(&p("both"), n("both-here"));
        there.write(&p("both"), n("both-there")).await;
        fs::remove_file(a.at(&p("delete"))).unwrap();
        there.remove(&p("removed")).await;
        a.mv(&p("moved"), &p("new place"));
        there.remove(&p("gone")).await;
        a.write(&p("gone/new"), n("in-gone"));
        fs::create_dir_all(a.at(&p("deep/er"))).unwrap();
        a.write(&p("deep/er/new"), n("new"));
        a.write(&p("same name"), n("name-here"));
        there.write(&p("same name"), n("name-there")).await;
        there.folder(&p("folder")).await;
        there.write(&p("folder/x"), n("folder")).await;
        let fuse = Fuse::after(steps);
        a.start(fuse.clone());
        let begun = std::time::Instant::now();
        while begun.elapsed() < Duration::from_secs(10) {
            match a.step().await {
                Ok(done) if done.again.is_none_or(|again| again > Duration::from_secs(1)) => break,
                Ok(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                Err(_) => break,
            }
        }
        a.start(Fuse::default());
        a.sync_well().await;
        let tree: BTreeMap<_, _> = a.tree().into_iter().filter(|(path, _)| path.starts_with(&format!("{dir}/"))).collect();
        let have = texts(&tree);
        for what in ["mine", "theirs", "both-here", "both-there", "in-gone", "new", "name-here", "name-there", "folder"] {
            assert!(have.contains(&n(what)), "stopped after {steps} steps, “{what}” is lost: {tree:#?}");
        }
        for name in ["delete", "removed", "gone/x", "moved"] {
            assert!(!tree.contains_key(&p(name)), "stopped after {steps} steps, “{name}” is back: {tree:#?}");
        }
        assert!(tree.contains_key(&p("new place/x")));
        if !fuse.has_blown() {
            // It came to the end this time.
            assert_eq!(tree.len(), 15, "{tree:#?}");
            assert_eq!(a.tree(), there.tree().await);
            return steps;
        }
    }
    unreachable!()
}

/// A large file whose connection is cut again and again arrives all the same,
/// and goes on where it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_breaks() {
    let world = World::new().await;
    let line = Line::to(&world.base).await;
    let mut a = world.computer("Ann").await;
    a.server.address = line.address.clone();
    a.start(Fuse::default());
    a.sync_well().await;
    let data: Vec<u8> = (0..30_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let mut b = world.computer("Ann").await;
    b.server.address = line.address.clone();
    for (c, piece) in [(&mut a, 14_000_000), (&mut b, 7_000_000)] {
        c.start(Fuse::default());
        if piece > 10_000_000 {
            c.write("large", &data);
        }
        let mut tries = 0;
        loop {
            // The same process goes on, or a new one.
            if tries % 2 == 1 {
                c.start(Fuse::default());
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
            line.cut_after(piece);
            if c.step().await.is_ok_and(|done| done.again.is_none_or(|again| again > Duration::from_millis(50))) {
                break;
            }
            tries += 1;
            assert!(tries < 12, "it starts over each time");
        }
        assert!(tries >= 2, "it was never cut");
        line.mend();
        c.sync_well().await;
    }
    assert!(fs::read(b.at("large")).unwrap() == data);
}

/// Two computers of the same person, on which anything happens at any time.
async fn chaos(seed: u64) {
    let mut dice = Dice(seed);
    let world = World::new().await;
    let line = Line::to(&world.base).await;
    let mut computers = vec![world.computer("Ann").await, world.computer("Ann").await];
    for computer in &mut computers {
        computer.server.address = line.address.clone();
        // This isn't about many deletions.
        computer.settings.many = 100_000;
        computer.start(Fuse::default());
        computer.sync_well().await;
    }
    let mut living: BTreeSet<String> = BTreeSet::new();
    let mut log = vec![];
    for turn in 0..120 {
        let who = dice.roll(2);
        let computer = &computers[who];
        let tree = computer.tree();
        let pick = |dice: &mut Dice, want: &dyn Fn(&str) -> bool| {
            let found: Vec<_> = tree.iter().filter(|(_, text)| want(text)).map(|(path, _)| path.clone()).collect();
            (!found.is_empty()).then(|| found[dice.roll(found.len())].clone())
        };
        let folder = match pick(&mut dice, &|text| text == "/") {
            Some(folder) if dice.roll(3) > 0 => format!("{folder}/"),
            _ => String::new(),
        };
        // Few names, so that they meet.
        let name = format!("{folder}{}", ["a", "b", "c", "d.txt", "e.key"][dice.roll(5)]);
        let text = format!("text-{seed}-{turn}");
        let before = all_texts(computer);
        let mut what = String::new();
        match dice.roll(12) {
            // Written in place, or saved by way of a new file.
            0..=3 if !name.ends_with(".key") => {
                if !tree.contains_key(&name) || tree[&name].starts_with("text-") {
                    what = format!("write {name}");
                    if dice.roll(2) == 0 {
                        computer.write(&name, &text);
                    } else {
                        computer.write("~$new", &text);
                        computer.mv("~$new", &name);
                    }
                    living.insert(text);
                }
            }
            4 => {
                let name = format!("{folder}e.key");
                what = format!("package {name}");
                fs::create_dir_all(computer.at(&name)).unwrap();
                computer.write(&format!("{name}/{}", dice.roll(3)), &text);
                living.insert(text);
            }
            5 if !tree.contains_key(&name) && !name.ends_with(".key") => {
                what = format!("folder {name}");
                fs::create_dir(computer.at(&name)).unwrap();
            }
            6..=7 => {
                if let Some(from) = pick(&mut dice, &|_| true)
                    && !name.starts_with(&format!("{from}/"))
                    && (from.ends_with(".key") == name.ends_with(".key"))
                    // What is replaced is meant to be. A folder can't be.
                    && tree.get(&name).is_none_or(|text| text.starts_with("text-") && tree[&from].starts_with("text-"))
                {
                    what = format!("move {from} to {name}");
                    computer.mv(&from, &name);
                }
            }
            8 => {
                if let Some(path) = pick(&mut dice, &|text| text.starts_with("text-")) {
                    what = format!("delete {path}");
                    fs::remove_file(computer.at(&path)).unwrap();
                }
            }
            9 if dice.roll(3) == 0 => {
                if let Some(path) = pick(&mut dice, &|text| text == "/" || text == "package") {
                    what = format!("delete all of {path}");
                    fs::remove_dir_all(computer.at(&path)).unwrap();
                }
            }
            _ => {}
        }
        // What was here and isn't any more is gone because someone wanted it.
        // The same goes for one of two, as what was moved elsewhere can be
        // here twice for a while.
        let after = all_texts(computer);
        living.retain(|text| after.get(text) >= before.get(text));
        let gone: Vec<_> = tree.iter().filter(|(path, text)| text.starts_with("text-") && computer.tree().get(*path) != Some(text)).collect();
        tracing::info!("{turn}: {who} {what}");
        log.push(format!("{turn}: {who} {what} {}", if gone.is_empty() { String::new() } else { format!("instead of {gone:?}") }));
        // Sync now and then, and be stopped or cut off now and then.
        if dice.roll(3) == 0 {
            let who = dice.roll(2);
            let mut fuse = Fuse::default();
            match dice.roll(4) {
                0 => fuse = Fuse::after(dice.roll(40) as i64),
                1 => line.cut_after(dice.roll(20_000) as i64),
                _ => {}
            }
            computers[who].start(fuse);
            tokio::time::sleep(Duration::from_millis(dice.roll(50) as u64)).await;
            tracing::info!("{turn}: sync {who}");
            let done = computers[who].step().await;
            tracing::info!("{turn}: sync {who} ends: {:?}", done.as_ref().map(|done| &done.problems));
            log.push(format!("{turn}: sync {who}: {:?}", done.map(|done| done.problems).map_err(|e| e.to_string())));
            line.mend();
            computers[who].start(Fuse::default());
        }
    }
    agree(&mut computers, &log).await;
    let have = all_texts(&computers[0]);
    let lost: Vec<_> = living.iter().filter(|text| !have.contains_key(*text)).collect();
    assert!(lost.is_empty(), "seed {seed} lost {lost:?}\n{}\n{:#?}", log.join("\n"), computers[0].tree());
}

/// Collects what the client says that it does.
#[derive(Clone, Default)]
struct Trace(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Trace {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `FILER_SEEDS=100-200` tries others. Of those that fail, all that happened
/// is in `target/tmp/seed-….txt`.
#[test]
fn anything_at_any_time() {
    let seeds = std::env::var("FILER_SEEDS").unwrap_or_else(|_| "0-12".into());
    let (from, to) = seeds.split_once('-').unwrap();
    let left = Mutex::new(from.parse::<u64>().unwrap()..to.parse().unwrap());
    let failed = Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                while let Some(seed) = { left.lock().unwrap().next() } {
                    // Its server ends with it.
                    let trace = Trace::default();
                    let writer = trace.clone();
                    let log = tracing_subscriber::fmt().with_env_filter("filer=trace,crash=trace").with_ansi(false).without_time();
                    let log = tracing::Dispatch::new(log.with_writer(move || writer.clone()).finish());
                    let mut runtime = tokio::runtime::Builder::new_multi_thread();
                    // For as long as the thread lives.
                    runtime.on_thread_start(move || std::mem::forget(tracing::dispatcher::set_default(&log)));
                    let runtime = runtime.worker_threads(2).enable_all().build().unwrap();
                    let done = runtime.block_on(async {
                        tokio::time::timeout(Duration::from_secs(120), tokio::spawn(chaos(seed))).await
                    });
                    if !matches!(done, Ok(Ok(()))) {
                        eprintln!("seed {seed} {}", if done.is_ok() { "failed" } else { "never ended" });
                        failed.lock().unwrap().push(seed);
                        let path = format!("{}/seed-{seed}.txt", env!("CARGO_TARGET_TMPDIR"));
                        fs::write(path, &*trace.0.lock().unwrap()).unwrap();
                    }
                    runtime.shutdown_background();
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "seeds that failed: {failed:?}");
}
