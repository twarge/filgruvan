//! The service: syncs all accounts for as long as it runs.

use crate::{
    account::{self, Account, Lock, Status},
    disk::Disk,
    error::{Error, Result, SIGN_IN_AGAIN},
    leave::leave,
    records::Records,
    server::Server,
    sync::{Engine, Settings},
    watch::Watch,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::UnixDatagram, sync::Notify, task::JoinHandle};

/// How often everything is looked at, even if nothing seems to have happened…
const REGULARLY: Duration = Duration::from_secs(600);
/// …and if not all folders can be watched.
const OFTEN: Duration = Duration::from_secs(60);
/// What has to go on before this isn't done yet.
const SOON: Duration = Duration::from_secs(5);

const LEAVING: &str = "Signing out";

fn seconds() -> i64 {
    crate::disk::now() / 1_000_000_000
}

pub fn engine(account: &Account, settings: Settings) -> Result<Engine> {
    let disk = Disk::open(&account.folder, &account.folder_id)?;
    let records = Records::open(&account.records())?;
    Ok(Engine::new(account.server()?, disk, records, account.folder_id.clone(), account.person.clone(), settings))
}

/// Tells a running service that something is new. Whether there is one.
pub fn wake() -> bool {
    let sent = || -> Result<usize> { Ok(std::os::unix::net::UnixDatagram::unbound()?.send_to(b"look", account::socket("filer.sock")?)?) };
    sent().is_ok()
}

pub async fn run() -> Result<()> {
    let path = account::socket("filer.sock")?;
    if wake() {
        return Err(Error::Stop("Filer is running already.".into()));
    }
    _ = std::fs::remove_file(&path);
    let door = UnixDatagram::bind(&path)?;
    let mut running: HashMap<PathBuf, (JoinHandle<()>, Arc<Notify>)> = HashMap::new();
    loop {
        for account in Account::all()?.into_iter().filter(|account| account.ended.is_none()) {
            let key = account.kept.clone();
            if let Some((task, news)) = running.get(&key)
                && !task.is_finished()
            {
                news.notify_one();
                continue;
            }
            // Someone may be signing out by hand just now.
            let Some(lock) = account.lock()? else { continue };
            let news = Arc::new(Notify::new());
            running.insert(key, (tokio::spawn(serve(account, lock, news.clone())), news));
        }
        let mut word = [0; 16];
        _ = tokio::time::timeout(OFTEN, door.recv(&mut word)).await;
        // Several at once are one.
        while door.try_recv(&mut word).is_ok() {}
    }
}

/// One account, until it ends.
async fn serve(mut account: Account, lock: Lock, news: Arc<Notify>) {
    let _lock = lock;
    tracing::info!("syncing {} with {}", account.folder.display(), account.address);
    let status = Arc::new(Mutex::new(Status { state: "Starting".into(), ..account.status() }));
    let show = |change: &dyn Fn(&mut Status)| {
        let mut status = status.lock().unwrap();
        change(&mut status);
        account.show(&status);
    };
    let watch = Watch::start(news.clone()).ok();
    let mut listening: Option<JoinHandle<()>> = None;
    let mut engine: Option<Engine> = None;
    let mut pause = Duration::from_secs(1);
    let ended = loop {
        let begun = Instant::now();
        let done = match &mut engine {
            Some(engine) => engine.settle().await,
            None => match self::engine(&account, Settings::default()) {
                Ok(mut new) => {
                    // Nobody else has these yet.
                    if let Some(work) = Arc::get_mut(&mut new.work) {
                        work.disk.watch = watch.clone();
                    }
                    let (seen, shown, shower) = (Mutex::new(Instant::now()), status.clone(), account.clone());
                    new.tell = Box::new(move |left| {
                        let mut last = seen.lock().unwrap();
                        if left > 0 && last.elapsed() > Duration::from_secs(1) {
                            *last = Instant::now();
                            let mut status = shown.lock().unwrap();
                            status.left = left;
                            if status.state != LEAVING {
                                status.state = "Syncing".into();
                            }
                            shower.show(&status);
                        }
                    });
                    let is_leaving = new.work.records().get("leaving").is_ok_and(|leaving| leaving.is_some())
                        || asked_to_leave(&account);
                    let server = new.work.server.clone();
                    engine = Some(new);
                    if is_leaving {
                        break None;
                    }
                    let news = news.clone();
                    listening = Some(tokio::spawn(async move {
                        loop {
                            if let Err(e) = server.listen(|| news.notify_one()).await {
                                tracing::debug!("not listening: {e}");
                            }
                            // What was missed is asked for.
                            tokio::time::sleep(Duration::from_secs(15)).await;
                            news.notify_one();
                        }
                    }));
                    continue;
                }
                Err(e) => Err(e),
            },
        };
        let is_unwatched = watch.as_ref().is_none_or(|watch| watch.was_full());
        let wait = match done {
            Ok(outcome) => {
                pause = Duration::from_secs(1);
                // Something was saved just now, or there is more than fits into
                // one round.
                let is_done = outcome.again.is_none_or(|again| again >= SOON);
                let state = if !is_done {
                    "Syncing"
                } else if outcome.problems.is_empty() && outcome.held == 0 {
                    "Up to date"
                } else {
                    "Something needs you"
                };
                show(&|status| {
                    *status = Status {
                        state: state.into(),
                        left: 0,
                        held: outcome.held,
                        problems: outcome.problems.clone(),
                        recovered: outcome.recovered.clone(),
                        synced: if is_done { Some(seconds()) } else { status.synced },
                        is_unwatched,
                    };
                });
                outcome.again.unwrap_or(REGULARLY).min(if is_unwatched { OFTEN } else { REGULARLY })
            }
            Err(e) if e.is("signed_out") => break Some("The server ended the session.".to_owned()),
            Err(e) => {
                tracing::info!("{e}");
                let waits = e.is(SIGN_IN_AGAIN);
                let how = if waits { format!(" Use: filer sign-in {}", account.address) } else { String::new() };
                show(&|status| (status.state, status.left) = (format!("{e}{how}"), 0));
                // It may be another disk that is there when it is back, or
                // another session.
                if waits || matches!(e, Error::Stop(_)) {
                    engine = None;
                    if let Some(listening) = listening.take() {
                        listening.abort();
                    }
                }
                pause = (pause * 2).min(OFTEN);
                pause
            }
        };
        if asked_to_leave(&account) {
            break None;
        }
        // Someone who writes all the time mustn't keep the computer busy.
        let rest = Duration::from_millis(500).max(begun.elapsed().min(Duration::from_secs(1)) * 5);
        _ = tokio::time::timeout(wait, news.notified()).await;
        tokio::time::sleep(rest.min(wait)).await;
        if asked_to_leave(&account) {
            break None;
        }
    };
    if let Some(listening) = listening {
        listening.abort();
    }
    show(&|status| *status = Status { state: LEAVING.into(), ..Status::default() });
    let done = match &mut engine {
        Some(engine) => part(&mut account, engine, ended).await,
        None => abandon(&mut account).await,
    };
    if let Err(e) = done {
        tracing::error!("signing out isn’t complete, and will go on: {e}");
        tokio::time::sleep(OFTEN).await;
    }
}

/// The request stays until all is done, so a stop in between doesn't end it.
fn asked_to_leave(account: &Account) -> bool {
    account.records().exists() && Records::open(&account.records()).and_then(|records| records.is_requested("leave")).unwrap_or(false)
}

async fn log_out(server: &Server) {
    // The server may be out of reach. The session ends by itself then.
    _ = server.call::<serde_json::Value>(hyper::Method::POST, "/auth/logout", &serde_json::json!({})).await;
}

/// Ends an account whose folder can't be opened, and touches nothing there.
pub async fn abandon(account: &mut Account) -> Result<()> {
    if let Ok(server) = account.server() {
        log_out(&server).await;
    }
    account.ended = Some(format!("{} couldn’t be opened, so whatever is in it is still there.", account.folder.display()));
    account.save()?;
    account.clear()
}

/// Syncs until all is sent. What was saved just now has to be left alone for
/// a moment first. A file that is written to all the time isn't waited for.
async fn send_the_rest(engine: &mut Engine) -> Result<()> {
    let mut waited = 0;
    while let Some(wait) = engine.settle().await?.again
        && wait < SOON
        && waited < 15
    {
        waited += u32::from(!wait.is_zero());
        tokio::time::sleep(wait).await;
    }
    Ok(())
}

/// Ends an account here. `why` if it wasn't asked for here.
pub async fn part(account: &mut Account, engine: &mut Engine, why: Option<String>) -> Result<()> {
    if let Some(why) = &why {
        engine.work.records().set("ended", why)?;
    } else if engine.work.records().get("leaving")?.is_none()
        && let Err(e) = send_the_rest(engine).await
    {
        tracing::warn!("the latest changes couldn’t be sent: {e}");
    }
    let why = engine.work.records().get("ended")?;
    let unsent = leave(engine).await?;
    if why.is_none() {
        log_out(&engine.work.server).await;
    }
    let place = unsent.map(|unsent| format!("What was never sent, or belongs only here, is in {}.", unsent.display()));
    let words = [why.clone(), place].into_iter().flatten().collect::<Vec<_>>().join(" ");
    tracing::info!("signed out of {}. {words}", account.address);
    if words.is_empty() {
        return account.remove();
    }
    // Someone will want to know.
    account.ended = Some(words);
    account.save()?;
    account.clear()
}
