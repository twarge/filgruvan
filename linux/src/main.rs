//! `filer`: keeps a folder in sync with a Filgruvan server.

use clap::{Parser, Subcommand};
use filer::{
    account::{self, Account},
    error::{Error, Result, SIGN_IN_AGAIN},
    records, run, server, sign_in,
    sync::Settings,
};
use std::{
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

/// Keeps a folder in sync with a Filgruvan server.
#[derive(Parser)]
#[command(name = "filer", version)]
struct Arguments {
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Sign in to a server, and keep its files in ~/Filer from then on
    SignIn {
        /// The server's address, such as files.example.com
        address: String,
        /// Where to keep the files, instead of ~/Filer
        #[arg(long)]
        folder: Option<PathBuf>,
        /// Sign in on another computer, and type in a code here
        #[arg(long)]
        code: bool,
    },
    /// Show what is going on, and what needs a look
    Status,
    /// Send what is new, then take the files off this computer
    SignOut {
        /// Which server, if there are several
        address: Option<String>,
    },
    /// Delete the many files on the server that were deleted here
    Delete,
    /// Fetch the many files again that were deleted here
    PutBack,
    /// Sync until stopped. The service does this
    Run,
    /// What the browser starts after a sign-in
    #[command(hide = true)]
    SignedIn { address: String },
}

#[tokio::main]
async fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_env("FILER_LOG").unwrap_or_else(|_| "filer=info".into());
    // The journal has its own clock.
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).without_time().with_ansi(std::io::stderr().is_terminal()).with_writer(std::io::stderr).init();
    let done = match Arguments::parse().what {
        What::SignIn { address, folder, code } => start(&address, folder, code).await,
        What::Status => status(),
        What::SignOut { address } => sign_out(address.as_deref()).await,
        What::Delete => answer("delete"),
        What::PutBack => answer("put-back"),
        What::Run => run::run().await,
        What::SignedIn { address } => sign_in::hand_over(&address),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn stop<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Stop(why.into()))
}

fn systemctl(arguments: &[&str]) -> bool {
    let done = Command::new("systemctl").arg("--user").args(arguments).stdout(Stdio::null()).stderr(Stdio::null()).status();
    done.is_ok_and(|status| status.success())
}

async fn start(text: &str, folder: Option<PathBuf>, by_code: bool) -> Result<()> {
    let Some(address) = server::address(text) else {
        return stop("That isn’t an address of a server. It looks like files.example.com.");
    };
    let others = Account::all()?;
    if let Some(known) = others.iter().find(|other| other.address == address && other.ended.is_none()) {
        // The server was restored from a backup, perhaps.
        if known.server()?.own_space().await.is_err_and(|e| e.is(SIGN_IN_AGAIN)) {
            let (token, person) = sign_in::sign_in(server::Server::new(address, None)?, by_code).await?;
            sign_in::renew(known, &token).await?;
            println!("Signed in as {person}. {} goes on where it was.", known.folder.display());
            if !run::wake() {
                println!("Start syncing with: systemctl --user start filer, or: filer run");
            }
            return Ok(());
        }
        return stop(format!("{} is in sync with it already, for {}.", known.folder.display(), known.person));
    }
    let is_chosen = folder.is_some();
    let mut folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        None => account::free_folder(&address, None, &others)?,
    };
    let is_within = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
    if let Some(other) = others.iter().find(|other| other.ended.is_none() && is_within(&other.folder, &folder)) {
        return stop(format!("{} belongs to {} already.", other.folder.display(), other.address));
    }
    let server = server::Server::new(address.clone(), None)?;
    if !server.is_there().await? {
        return stop(format!("There is no Filgruvan server at {address}"));
    }
    let (token, person) = sign_in::sign_in(server, by_code).await?;
    if !is_chosen {
        // Only now does the server say its name. Without it, the address does.
        let name = server::Server::new(address.clone(), Some(token.clone()))?.drive_name().await.ok().flatten();
        folder = account::free_folder(&address, name.as_deref(), &others)?;
    }
    let account = sign_in::add(&address, &folder, &person, &token)?;
    println!("Signed in as {person}. Your files are on their way to {}.", account.folder.display());
    if run::wake() || systemctl(&["enable", "--now", "filer.service"]) {
        if std::env::var_os("SSH_CONNECTION").is_some() {
            println!("To sync also while you aren’t signed in to this computer: loginctl enable-linger");
        }
    } else {
        println!("Start syncing with: filer run");
    }
    Ok(())
}

fn status() -> Result<()> {
    let accounts = Account::all()?;
    if accounts.is_empty() {
        println!("Not signed in. Start with: filer sign-in files.example.com");
    }
    let mut is_well = true;
    for account in &accounts {
        println!("{}  ({}, {})", account.folder.display(), account.address.host_str().unwrap_or_default(), account.person);
        if let Some(why) = &account.ended {
            println!("  Signed out. {why}");
            continue;
        }
        if account.lock()?.is_some() {
            println!("  Not running. Start it with: systemctl --user start filer, or: filer run");
            is_well = false;
            continue;
        }
        let status = account.status();
        println!("  {}", status.words());
        if status.is_unwatched {
            println!("  There are more folders than the system watches for you, so changes take up to a minute.");
            println!("  An administrator can allow more: sysctl fs.inotify.max_user_watches=524288");
        }
        if status.held > 0 {
            println!("  {} files were deleted here. That is a lot, so the server still has them.", status.held);
            println!("    To delete them there too:  filer delete");
            println!("    To have them back here:    filer put-back");
        }
        for problem in &status.problems {
            println!("  {}\n    {}", problem.path, problem.why);
        }
        if !status.recovered.is_empty() {
            println!("  In Recovered, as it couldn’t be sent from where it was:");
        }
        for recovered in &status.recovered {
            println!("  {}\n    {}", recovered.path, recovered.why);
        }
        is_well &= status.held == 0 && status.problems.is_empty();
    }
    if is_well { Ok(()) } else { std::process::exit(2) }
}

/// Answers what `filer status` asked about many deletions.
fn answer(what: &str) -> Result<()> {
    let waiting: Vec<_> = Account::all()?.into_iter().filter(|account| account.ended.is_none() && account.status().held > 0).collect();
    if waiting.is_empty() {
        println!("Nothing is waiting for an answer now. See: filer status");
    }
    for account in waiting {
        let held = account.status().held;
        records::request(&account.records(), what, held)?;
        println!("{held} files {}.", if what == "delete" { "are being deleted on the server" } else { "are on their way back" });
    }
    run::wake();
    Ok(())
}

async fn sign_out(address: Option<&str>) -> Result<()> {
    let mut accounts = Account::all()?;
    if let Some(text) = address {
        let address = server::address(text);
        accounts.retain(|account| Some(&account.address) == address.as_ref());
    }
    let mut account = match accounts.len() {
        0 => return stop("Not signed in there."),
        1 => accounts.remove(0),
        _ => return stop("There are several. Say which one: filer sign-out files.example.com"),
    };
    if account.ended.is_some() {
        return account.remove();
    }
    if let Some(_lock) = account.lock()? {
        match run::engine(&account, Settings::default()) {
            Ok(mut engine) => run::part(&mut account, &mut engine, None).await?,
            Err(Error::Stop(why)) => {
                println!("{why}");
                run::abandon(&mut account).await?;
            }
            Err(e) => return Err(e),
        }
    } else {
        // The service is at it.
        records::request(&account.records(), "leave", 0)?;
        println!("Sending what is new, and taking the files off this computer…");
        loop {
            run::wake();
            tokio::time::sleep(Duration::from_millis(500)).await;
            let now = Account::all()?.into_iter().find(|now| now.kept == account.kept);
            match now {
                Some(now) if now.ended.is_none() => {}
                Some(now) => {
                    account.ended = now.ended;
                    break;
                }
                None => break,
            }
        }
    }
    println!("Signed out.{}", account.ended.as_ref().map(|words| format!(" {words}")).unwrap_or_default());
    if account.ended.is_some() {
        account.remove()?;
    }
    Ok(())
}
