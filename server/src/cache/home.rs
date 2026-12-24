//! A cache that someone runs as themselves, with all it needs in their home
//! folder. The line that an administrator gets on the website uses `--join` and
//! `--start`. `filgruvan cache` asks for the link the first time.
//! The service of a whole machine uses none of this.

use super::Settings;
use crate::{config::{TlsFiles, is_local}, crypto};
use std::{
    env, fs,
    io::{self, BufRead, IsTerminal, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use url::Url;

const EXAMPLE: &str = include_str!("../../cache.example.toml");
const ON_A_MAC: bool = cfg!(target_os = "macos");

/// Where the settings are if nobody says: the machine's, or else one's own.
pub fn settings() -> Result<PathBuf, String> {
    let machine = Path::new("/etc/filgruvan/cache.toml");
    if machine.exists() { Ok(machine.into()) } else { Ok(folder(".config", "XDG_CONFIG_HOME")?.join("filgruvan/cache.toml")) }
}

fn home() -> Result<PathBuf, String> {
    env::home_dir().filter(|home| home.is_absolute()).ok_or_else(|| "You have no home folder here. Name the settings with --config".into())
}

/// One of the folders that Linux lets people move.
fn folder(name: &str, variable: &str) -> Result<PathBuf, String> {
    let moved = env::var_os(variable).map(PathBuf::from).filter(|path| path.is_absolute());
    moved.map_or_else(|| Ok(home()?.join(name)), Ok)
}

/// Writes settings for a server. What is there already stays as it is.
pub fn create(path: &Path, server: &Url, size: u64) -> Result<(), String> {
    let data = if ON_A_MAC { home()?.join("Library/Caches") } else { folder(".cache", "XDG_CACHE_HOME")? }.join("filgruvan");
    create_with(path, server, size, &data)
}

fn create_with(path: &Path, server: &Url, size: u64, data: &Path) -> Result<(), String> {
    if path.exists() {
        let there = Settings::load(path)?.server;
        return if there == *server { Ok(()) } else { Err(format!("{} is there already, for {there}. Change it there", path.display())) };
    }
    if server.scheme() != "https" && !is_local(server) {
        return Err("The server’s address must begin with https".into());
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    let at = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    if !folder.exists() {
        fs::create_dir_all(folder).map_err(|e| at(folder, e))?;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).map_err(|e| at(folder, e))?;
    }
    let text = |value: &str| toml::Value::from(value).to_string();
    let changed = [
        ("server", text(server.as_str())),
        ("data", text(&data.to_string_lossy())),
        ("size", size.to_string()),
        ("require_fips", crypto::status().fips_mode.to_string()),
    ];
    let lines = EXAMPLE.lines().map(|line| {
        let new = changed.iter().find(|(name, _)| line.starts_with(&format!("{name} = ")));
        new.map_or(line.to_owned(), |(name, value)| format!("{name} = {value}")) + "\n"
    });
    fs::write(path, lines.collect::<String>()).map_err(|e| at(path, e))
}

/// One that nobody vouches for: the server tells the devices which it is.
pub fn certificate(TlsFiles { certificate, key }: &TlsFiles) -> Result<(), String> {
    if certificate.exists() && key.exists() {
        return Ok(());
    }
    if certificate.exists() || key.exists() {
        return Err(format!("There is only one of {} and {}", certificate.display(), key.display()));
    }
    run(Command::new("openssl")
        .args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "3650"])
        .args(["-subj", "/CN=filgruvan-cache", "-keyout"])
        .arg(key)
        .arg("-out")
        .arg(certificate))?;
    fs::set_permissions(key, fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", key.display()))
}

fn run(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let done = command.output().map_err(|e| format!("{name}: {e}"))?;
    if done.status.success() { Ok(()) } else { Err(format!("{name}: {}", String::from_utf8_lossy(&done.stderr).trim())) }
}

// MARK: - The first time

/// Whether there is someone to ask, and it is about a cache of their own.
pub fn can_ask() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && not_as_root().is_ok()
}

#[derive(Debug, PartialEq)]
pub struct Wanted {
    pub link: String,
    pub size: u64,
    pub at_login: bool,
}

/// Asks for what a new cache needs.
pub fn ask() -> Result<Wanted, String> {
    println!("There is no cache set up here yet. An administrator gets a link for it on the server’s website, under Caches.\n");
    ask_with(&mut io::stdin().lock(), &mut io::stdout()).map_err(|e| e.to_string())
}

fn ask_with(input: &mut impl BufRead, out: &mut impl Write) -> io::Result<Wanted> {
    let mut question = |out: &mut dyn Write, text: &str| -> io::Result<String> {
        write!(out, "{text} ")?;
        out.flush()?;
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Err(io::Error::other("Nothing was set up"));
        }
        Ok(line.trim().to_owned())
    };
    let link = loop {
        let text = question(out, "Link:")?;
        // Perhaps it is the whole line to paste.
        if let Some(link) = text.split_whitespace().find(|word| super::link(word).is_some()) {
            break link.to_owned();
        }
        writeln!(out, "That is no link such as https://files.example.com/cache/…")?;
    };
    let size = loop {
        let text = question(out, "Most disk space it may use, in GB [50]:")?;
        match if text.is_empty() { Ok(SIZE) } else { text.parse() } {
            Ok(size) if size > 0 => break size,
            _ => writeln!(out, "A whole number, at least 1")?,
        }
    };
    let at_login = !question(out, "Run it now, and whenever you are logged in? [Y/n]")?.to_lowercase().starts_with('n');
    Ok(Wanted { link, size, at_login })
}

/// In GB, if nobody says.
pub const SIZE: u64 = 50;

// MARK: - At login

const LABEL: &str = "com.twarge.filgruvan.cache";
const UNIT: &str = "filgruvan-cache.service";

/// The file that has the system start it, and where its log is.
fn agent() -> Result<(PathBuf, PathBuf), String> {
    Ok(if ON_A_MAC {
        (home()?.join(format!("Library/LaunchAgents/{LABEL}.plist")), home()?.join("Library/Logs/filgruvan-cache.log"))
    } else {
        (folder(".config", "XDG_CONFIG_HOME")?.join("systemd/user").join(UNIT), PathBuf::new())
    })
}

/// Starts it now and at every login. Once more, and it is started anew.
pub fn start(settings: &Path) -> Result<String, String> {
    not_as_root()?;
    Settings::load(settings)?.key()?;
    let settings = settings.canonicalize().map_err(|e| format!("{}: {e}", settings.display()))?;
    let program = env::current_exe().map_err(|e| e.to_string())?;
    let (file, log) = agent()?;
    fs::create_dir_all(file.parent().unwrap()).map_err(|e| format!("{}: {e}", file.display()))?;
    let text = if ON_A_MAC { plist(&program, &settings, &log) } else { unit(&program, &settings) };
    fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    if ON_A_MAC {
        _ = run(Command::new("launchctl").args(["bootout", &format!("{}/{LABEL}", domain())]));
        let mut tries = 0;
        // The old one may take a moment to end.
        while let Err(e) = run(Command::new("launchctl").args(["bootstrap", &domain()]).arg(&file)) {
            tries += 1;
            if tries == 20 {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(format!("It runs now, and whenever you are logged in. Its log is {}", log.display()))
    } else {
        for arguments in [&["daemon-reload"][..], &["enable", UNIT], &["restart", UNIT]] {
            run(Command::new("systemctl").arg("--user").args(arguments))?;
        }
        Ok(format!(
            "It runs now, and whenever you are logged in. To have it run without that: loginctl enable-linger\n\
             Its log: journalctl --user -u {UNIT}"
        ))
    }
}

/// Ends it, also for later logins. The settings and files stay.
pub fn stop() -> Result<String, String> {
    not_as_root()?;
    let (file, _) = agent()?;
    if !file.exists() {
        return Err("It wasn’t started with --start".into());
    }
    if ON_A_MAC {
        // It fails if it doesn't run.
        _ = run(Command::new("launchctl").args(["bootout", &format!("{}/{LABEL}", domain())]));
    } else {
        run(Command::new("systemctl").args(["--user", "disable", "--now", UNIT]))?;
    }
    fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok("It has stopped, and won’t start at login.".into())
}

fn domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}

fn not_as_root() -> Result<(), String> {
    if unsafe { libc::geteuid() } == 0 { Err("This is for a cache of your own, without sudo".into()) } else { Ok(()) }
}

fn plist(program: &Path, settings: &Path, log: &Path) -> String {
    let text = |path: &Path| path.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>--config</string>
		<string>{}</string>
		<string>cache</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>ThrottleInterval</key>
	<integer>10</integer>
	<key>Umask</key>
	<integer>63</integer>
	<key>StandardErrorPath</key>
	<string>{2}</string>
	<key>StandardOutPath</key>
	<string>{2}</string>
</dict>
</plist>
"#,
        text(program),
        text(settings),
        text(log)
    )
}

fn unit(program: &Path, settings: &Path) -> String {
    let text = |path: &Path| {
        let path = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{}\"", path.replace('%', "%%").replace('$', "$$"))
    };
    format!(
        "[Unit]\nDescription=Filgruvan cache for an office\n\n\
         [Service]\nExecStart={} --config {} cache\nRestart=always\nRestartSec=5\nNoNewPrivileges=yes\nUMask=0077\nLimitCORE=0\n\n\
         [Install]\nWantedBy=default.target\n",
        text(program),
        text(settings)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_ones_own() {
        let dir = tempfile::tempdir().unwrap();
        let (path, data) = (dir.path().join("a \"b\"/cache.toml"), dir.path().join("kept"));
        let server: Url = "https://files.example.com".parse().unwrap();
        assert!(create_with(&path, &"http://files.example.com".parse().unwrap(), 50, &data).is_err());
        assert!(!path.parent().unwrap().exists());
        create_with(&path, &server, 50, &data).unwrap();
        let settings = Settings::load(&path).unwrap();
        assert_eq!((&settings.server, &settings.data, settings.size), (&server, &data, 50));
        assert_eq!(settings.require_fips, crypto::status().fips_mode);
        settings.prepare().unwrap();
        let tls = settings.tls.clone().unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(path.parent().unwrap()), mode(&tls.key), mode(&settings.key_file)), (0o700, 0o600, 0o600));

        // Again changes nothing, and another server is no reason to.
        let all = || [&path, &tls.key, &tls.certificate, &settings.key_file].map(|path| fs::read(path).unwrap());
        let was = all();
        create_with(&path, &server, 70, &data).unwrap();
        settings.prepare().unwrap();
        assert!(create_with(&path, &"https://other.example.com".parse().unwrap(), 50, &data).is_err());
        assert_eq!(all(), was);
        // Half a certificate is not replaced either.
        fs::remove_file(&tls.key).unwrap();
        assert!(settings.prepare().unwrap_err().contains("only one"));
    }

    #[test]
    fn it_asks_until_it_knows() {
        let ask = |typed: &str| {
            let mut out = vec![];
            let wanted = ask_with(&mut typed.as_bytes(), &mut out).ok();
            (wanted.map(|w| (w.link, w.size, w.at_login)), String::from_utf8(out).unwrap())
        };
        let link = "https://files.example.com/cache/abc";
        assert_eq!(ask(&format!("{link}\n\n\n")).0, Some((link.into(), 50, true)));
        assert_eq!(ask(&format!("curl -fsSL {link} | sh\n200\nn\n")).0, Some((link.into(), 200, false)));
        let (wanted, told) = ask(&format!("\nfiles.example.com\n{link}\nmuch\n0\n5\ny\n"));
        assert_eq!(wanted, Some((link.into(), 5, true)));
        assert_eq!((told.matches("no link").count(), told.matches("whole number").count()), (2, 2));
        assert_eq!(ask(&format!("{link}\n")).0, None, "it ended before the last answer");
    }

    #[test]
    fn paths_stay_whole() {
        let (program, settings) = (Path::new("/a & b/filgruvan"), Path::new("/50% \"x\"/$y.toml"));
        assert!(plist(program, settings, Path::new("/log")).contains("<string>/a &amp; b/filgruvan</string>"));
        assert!(unit(program, settings).contains(r#"ExecStart="/a & b/filgruvan" --config "/50%% \"x\"/$$y.toml" cache"#));
    }
}
