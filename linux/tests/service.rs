//! The program itself, as someone uses it, and the service.
#![cfg(target_os = "linux")]

mod common;

use common::{World, visit};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Home {
    dir: tempfile::TempDir,
    service: Option<Child>,
}

impl Drop for Home {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Home {
    fn new() -> Self {
        Self { dir: tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap(), service: None }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn filer(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_filer"));
        fs::create_dir_all(self.at("run")).unwrap();
        fs::create_dir_all(self.at("bin")).unwrap();
        // Not the real service of whoever runs this.
        let stub = self.at("bin/systemctl");
        if !stub.exists() {
            script(&stub, "#!/bin/sh\nexit 1\n");
        }
        command.args(arguments).env_clear().env("HOME", self.dir.path()).env("XDG_RUNTIME_DIR", self.at("run"));
        command.env("PATH", format!("{}:/usr/bin:/bin", self.at("bin").display())).env("FILER_LOG", "filer=debug");
        command
    }

    fn run(&self, arguments: &[&str]) -> (i32, String) {
        let done = self.filer(arguments).output().unwrap();
        (done.status.code().unwrap_or(-1), String::from_utf8_lossy(&[done.stdout, done.stderr].concat()).into_owned())
    }

    fn serve(&mut self) {
        let log = fs::OpenOptions::new().create(true).append(true).open(self.at("log")).unwrap();
        self.service = Some(self.filer(&["run"]).stderr(log).spawn().unwrap());
    }

    fn kill(&mut self) {
        if let Some(mut service) = self.service.take() {
            _ = service.kill();
            _ = service.wait();
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.at("log")).unwrap_or_default()
    }

    async fn until(&self, what: &str, is_so: impl Fn() -> bool) {
        let begun = Instant::now();
        while !is_so() {
            assert!(begun.elapsed() < Duration::from_secs(40), "waited for: {what}\n{}\n{}", self.run(&["status"]).1, self.log());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Signs in with a code, which is read in another computer's browser.
    async fn sign_in(&self, world: &World, who: &str) {
        let (is_in, rest) = self.try_sign_in(world, who).await;
        assert!(is_in && rest.contains("That isn’t a code") && rest.contains(&format!("Signed in as {who}")), "{rest}");
    }

    async fn try_sign_in(&self, world: &World, who: &str) -> (bool, String) {
        let mut child = self.filer(&["sign-in", &world.base]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut address = String::new();
        while !address.trim().starts_with("http") {
            address.clear();
            assert!(out.read_line(&mut address).unwrap() > 0, "it shows no address");
        }
        assert!(address.contains("show=1"));
        let (_, page) = visit(address.trim(), who).await;
        let code = page.split("class=\"code\">").nth(1).unwrap().split('<').next().unwrap();
        writeln!(child.stdin.take().unwrap(), "nonsense\n{}", code.to_lowercase()).unwrap();
        let mut rest = String::new();
        out.read_to_string(&mut rest).unwrap();
        child.stderr.take().unwrap().read_to_string(&mut rest).unwrap();
        (child.wait().unwrap().success(), rest)
    }
}

fn script(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn is(path: PathBuf, text: &str) -> bool {
    fs::read_to_string(path).is_ok_and(|found| found == text)
}

#[tokio::test(flavor = "multi_thread")]
async fn from_sign_in_to_sign_out() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.write("first.txt", "from the server").await;
    let mut home = Home::new();
    assert!(home.run(&["status"]).1.contains("Not signed in"));
    home.sign_in(&world, "Ann").await;
    let kept = home.at(".local/state/filer").join(format!("127.0.0.1_{}", world.app.config.listen.port()));
    assert_eq!((mode(&kept), mode(&kept.join("token")), mode(&home.at("Filer"))), (0o700, 0o600, 0o700));
    let (code, text) = home.run(&["status"]);
    assert!(code == 2 && text.contains("Not running"), "{text}");
    assert!(home.run(&["sign-in", &world.base]).1.contains("in sync with it already"));

    home.serve();
    home.until("the first file", || is(home.at("Filer/My Files/first.txt"), "from the server")).await;
    home.until("a status", || home.run(&["status"]).1.contains("Up to date")).await;
    assert!(home.run(&["run"]).1.contains("running already"));

    // Both ways, and soon: much sooner than the regular look.
    let begun = Instant::now();
    fs::create_dir_all(home.at("Filer/My Files/a/b")).unwrap();
    fs::write(home.at("Filer/My Files/a/b/new.txt"), "from here").unwrap();
    while there.find("a/b/new.txt").await.is_none() {
        assert!(begun.elapsed() < Duration::from_secs(30), "{}", home.log());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    there.write("a/b/new.txt", "from there").await;
    home.until("a change from there", || is(home.at("Filer/My Files/a/b/new.txt"), "from there")).await;

    // The computer loses power, and someone works on before it is back.
    home.kill();
    fs::write(home.at("Filer/My Files/meanwhile.txt"), "while it was off").unwrap();
    there.write("there.txt", "elsewhere, while it was off").await;
    home.serve();
    home.until("what happened there", || is(home.at("Filer/My Files/there.txt"), "elsewhere, while it was off")).await;

    // The latest is sent before all goes.
    fs::write(home.at("Filer/My Files/last.txt"), "just now").unwrap();
    let (code, text) = home.run(&["sign-out"]);
    assert!(code == 0 && text.contains("Signed out.") && !text.contains("never sent"), "{text}\n{}", home.log());
    assert!(!home.at("Filer").exists() && !kept.exists(), "{text}\n{}", home.log());
    let tree = there.tree().await;
    assert!(["meanwhile.txt", "last.txt", "a/b/new.txt"].iter().all(|name| tree.contains_key(*name)), "{tree:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn signs_in_with_this_computers_browser() {
    let world = World::new().await;
    let home = Home::new();
    fs::create_dir_all(home.at(".local/share/applications")).unwrap();
    fs::write(home.at(".local/share/applications/filer.desktop"), "").unwrap();
    home.run(&["status"]);
    script(&home.at("bin/xdg-open"), "#!/bin/sh\necho \"$1\" > \"$HOME/opened.new\"\nmv \"$HOME/opened.new\" \"$HOME/opened\"\n");
    assert!(home.run(&["signed-in", "filgruvan://signed-in?code=x&state=y"]).1.contains("Nobody is waiting"));
    let child = home.filer(&["sign-in", &world.base]).env("DISPLAY", ":0").stdout(Stdio::piped()).spawn().unwrap();
    home.until("the browser", || home.at("opened").exists()).await;
    let address = fs::read_to_string(home.at("opened")).unwrap();
    // One that someone else began isn't taken.
    assert_eq!(home.run(&["signed-in", "filgruvan://signed-in?code=stolen&state=another"]).0, 0);
    let (headers, _) = visit(address.trim(), "Bob").await;
    let back = headers["location"].to_str().unwrap();
    assert_eq!(home.run(&["signed-in", back]).0, 0);
    let done = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&done.stdout).into_owned();
    assert!(done.status.success() && text.contains("Signed in as Bob"), "{text}");
}

/// The files stay, as they may be newer than the backup, and go on with a new
/// session of the same person.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_server_wants_a_new_sign_in() {
    let world = World::new().await;
    let mut home = Home::new();
    home.sign_in(&world, "Ann").await;
    home.serve();
    fs::create_dir_all(home.at("Filer/My Files")).unwrap();
    fs::write(home.at("Filer/My Files/before.txt"), "before").unwrap();
    let there = world.elsewhere("Ann").await;
    home.until("a status", || home.run(&["status"]).1.contains("Up to date")).await;
    while there.find("before.txt").await.is_none() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    world.app.db.run(|tx| Ok(filgruvan::db::restored(tx)?)).await.unwrap();
    fs::write(home.at("Filer/My Files/after.txt"), "after").unwrap();
    home.until("the reason", || home.run(&["status"]).1.contains("Sign in again.")).await;
    assert!(home.run(&["status"]).1.contains("Use: filer sign-in http"));
    let (is_in, text) = home.try_sign_in(&world, "Bob").await;
    assert!(!is_in && text.contains("has the files of Ann"), "{text}");
    home.sign_in(&world, "Ann").await;
    let there = world.elsewhere("Ann").await;
    while there.find("after.txt").await.is_none() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    home.until("a status", || home.run(&["status"]).1.contains("Up to date")).await;
    assert!(is(home.at("Filer/My Files/before.txt"), "before"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_ends_the_session() {
    let world = World::new().await;
    let mut home = Home::new();
    home.sign_in(&world, "Ann").await;
    home.serve();
    home.until("a status", || home.run(&["status"]).1.contains("Up to date")).await;
    fs::write(home.at("Filer/My Files/sent.txt"), "sent").unwrap();
    let there = world.elsewhere("Ann").await;
    while there.find("sent.txt").await.is_none() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    home.until("a status", || home.run(&["status"]).1.contains("Up to date")).await;
    home.kill();
    world.sql("DELETE FROM sessions WHERE kind = 'device'").await;
    fs::write(home.at("Filer/My Files/unsent.txt"), "unsent").unwrap();
    home.serve();
    home.until("the end", || home.run(&["status"]).1.contains("The server ended the session")).await;
    assert!(!home.at("Filer").exists());
    let apart = fs::read_dir(home.dir.path()).unwrap().flatten().find(|entry| entry.file_name().to_string_lossy().starts_with("Filer - Not Sent")).unwrap().path();
    assert!(is(apart.join("My Files/unsent.txt"), "unsent") && !apart.join("My Files/sent.txt").exists());
    // It can begin anew.
    home.sign_in(&world, "Ann").await;
    home.until("the file again", || is(home.at("Filer/My Files/sent.txt"), "sent")).await;
}

/// A disk that isn't connected looks like an empty folder, or none at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_missing_folder_deletes_nothing() {
    let world = World::new().await;
    let there = world.elsewhere("Ann").await;
    there.write("dear.txt", "dear").await;
    let mut home = Home::new();
    home.sign_in(&world, "Ann").await;
    home.serve();
    home.until("the file", || is(home.at("Filer/My Files/dear.txt"), "dear")).await;
    fs::rename(home.at("Filer"), home.at("Away")).unwrap();
    fs::create_dir(home.at("Filer")).unwrap();
    home.until("a warning", || home.run(&["status"]).1.contains("isn’t the folder that was set up")).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(there.find("dear.txt").await.is_some() && home.at("Away/My Files/dear.txt").exists());
    let (_, text) = home.run(&["sign-out"]);
    assert!(text.contains("couldn’t be opened") && home.at("Away/My Files/dear.txt").exists(), "{text}\n{}", home.log());
}
