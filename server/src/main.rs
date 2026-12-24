use clap::{Parser, Subcommand};
use filgruvan::{
    app::{self, Lock},
    audit::{By, Entry, Event},
    auth::Provider,
    cache,
    config::Config,
    crypto, db,
    keys::MasterKeys,
    reader, serve,
    store::Store,
};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about = "Self-hosted, encrypted file sync")]
struct Arguments {
    /// The configuration file. By default /etc/filgruvan/filgruvan.toml. For the
    /// cache it is cache.toml there, or in ~/.config/filgruvan if there is none
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate the master key, create the local database and initialise the NAS store
    Init,
    /// Run the server
    Serve,
    /// Check the configuration, the cryptography, the NAS and Pocket ID
    Check,
    /// Decrypt every stored file to check for corruption
    Verify,
    /// Restore the database from a backup on the NAS
    Restore {
        /// Backup name (defaults to the latest backup)
        name: Option<String>,
        /// List available backups without restoring one
        #[arg(long)]
        list: bool,
    },
    /// Replace the master key, with the server stopped
    RotateKey,
    /// Hold encrypted copies of large files for the devices in an office
    Cache {
        /// Set it up here with a link that an administrator got on the website
        #[arg(long, value_name = "LINK")]
        join: Option<String>,
        /// Run it as yourself, now and whenever you are logged in
        #[arg(long, conflicts_with = "join")]
        start: bool,
        /// Stop what --start began
        #[arg(long, conflicts_with_all = ["join", "start"])]
        stop: bool,
    },
    /// Take the text out of a document. The reader service runs this
    ReadDocument,
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .init();
    match run(Arguments::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("filgruvan: {e}.");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: Arguments) -> Result<(), String> {
    // It must know nothing of this server, its settings included.
    if let Command::ReadDocument = arguments.command {
        return reader::answer(std::io::stdin(), std::io::stdout().lock()).map_err(|e| e.to_string());
    }
    if let Command::Cache { join, start, stop } = arguments.command {
        let path = arguments.config.map_or_else(cache::home::settings, Ok)?;
        if stop {
            println!("{}", cache::home::stop()?);
            return Ok(());
        }
        let set_up = |link: &str, size| {
            crypto::self_test()?;
            let (server, code) = cache::link(link).ok_or("That is no link such as https://files.example.com/cache/…")?;
            cache::home::create(&path, &server, size)?;
            let settings = cache::Settings::load(&path)?;
            settings.prepare()?;
            let name = runtime()?.block_on(cache::join(&settings, &code))?;
            println!("{} knows this cache now, as “{name}”.", settings.server.host_str().unwrap_or("The server"));
            Ok::<_, String>(())
        };
        if let Some(link) = join {
            return set_up(&link, cache::home::SIZE);
        }
        if !path.exists() && !start && cache::home::can_ask() {
            let wanted = cache::home::ask()?;
            set_up(&wanted.link, wanted.size)?;
            if wanted.at_login {
                println!("{}\nTo end that: filgruvan cache --stop", cache::home::start(&path)?);
            } else {
                println!("To run it: filgruvan cache");
            }
            return Ok(());
        }
        if !path.exists() {
            return Err(format!("There is no {}. Set the cache up with --join and a link from an administrator", path.display()));
        }
        if start {
            println!("{}", cache::home::start(&path)?);
            return Ok(());
        }
        let settings = cache::Settings::load(&path)?;
        return runtime()?.block_on(async { cache::run(settings, stop_signal()).await });
    }
    let config = Config::load(&arguments.config.unwrap_or("/etc/filgruvan/filgruvan.toml".into()))?;
    match arguments.command {
        Command::Init => init(&config),
        Command::Serve => runtime()?.block_on(async {
            let lock = Lock::take(&config)?;
            serve::serve(app::start(config, lock)?, stop_signal()).await
        }),
        Command::Check => check(&config),
        Command::Verify => verify(&config),
        Command::Restore { list: true, .. } => {
            Store::new(&config.storage, "", MasterKeys::load(&config.master_key)?)
                .backups()
                .map(|names| names.iter().for_each(|name| println!("{name}")))
                .map_err(|e| e.to_string())
        }
        Command::Restore { name, .. } => restore(&config, name),
        Command::RotateKey => rotate_key(&config),
        Command::Cache { .. } | Command::ReadDocument => unreachable!(),
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Runtime::new().map_err(|e| e.to_string())
}

/// It listens for them from here on, not only once it is waited for: a stop
/// just after the start is to be an orderly one too.
fn stop_signal() -> impl Future<Output = ()> + Send + 'static {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).unwrap();
    let mut interrupt = signal(SignalKind::interrupt()).unwrap();
    async move { tokio::select! { _ = terminate.recv() => {}, _ = interrupt.recv() => {} } }
}

fn init(config: &Config) -> Result<(), String> {
    crypto::self_test()?;
    let _lock = Lock::take(config)?;
    if config.database().exists() {
        return Err(format!("{} exists already", config.database().display()));
    }
    // A key made earlier is used again: it may open files that still matter.
    let made = !config.master_key.exists();
    if made {
        MasterKeys::generate().save(&config.master_key, false)?;
    }
    MasterKeys::load(&config.master_key)?;
    let store = Store::init(&config.storage).map_err(|e| e.to_string())?;
    db::Db::open(&config.database(), Some(&store))?;
    println!("The store is ready in {}.", config.storage.display());
    if made {
        println!(
            "\n  The master key is in {}.\n  Without it, nobody can open the files on the NAS. Copy it somewhere safe\n  and offline now, and never to the NAS itself.",
            config.master_key.display()
        );
    }
    Ok(())
}

fn check(config: &Config) -> Result<(), String> {
    crypto::self_test()?;
    let status = crypto::status();
    println!("Cryptography  {} on {}\n              {}", status.module, status.platform, status.detail);
    if config.require_fips && !status.fips_mode {
        return Err("the server won’t start outside FIPS mode".into());
    }
    let (_, store) = app::open(config)?;
    store.check().map_err(|e| e.to_string())?;
    let space = store.space().map_err(|e| e.to_string())?;
    let gigabytes = |n: u64| n / 1_000_000_000;
    println!("Storage       {}, {} GB free of {} GB", config.storage.display(), gigabytes(space.free), gigabytes(space.total));
    if let Some(tls) = &config.tls {
        let read = |p: &PathBuf| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
        crypto::Tls::new(&read(&tls.certificate)?, &read(&tls.key)?)?;
        println!("Certificate   {}", tls.certificate.display());
    }
    let provider = Provider::new(config)?;
    runtime()?.block_on(provider.check()).map_err(|e| format!("Pocket ID: {e}"))?;
    match runtime()?.block_on(reader::check(&config.document_reader)) {
        Ok(()) => println!("Documents     read by {}", config.document_reader.display()),
        // The server is of use without it.
        Err(why) => println!("Documents     Some are found by name only. {}: {why}", config.document_reader.display()),
    }
    println!("Pocket ID     {}\n\nEverything is in order.", config.sign_in.issuer);
    Ok(())
}

fn objects(db: &db::Db) -> Result<Vec<(String, u64)>, String> {
    db.run_blocking(|tx| {
        let mut query = tx.prepare("SELECT id, size FROM objects ORDER BY id")?;
        Ok(query.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
    })
    .map_err(|e| format!("{e:?}"))
}

fn verify(config: &Config) -> Result<(), String> {
    let (db, store) = app::open(config)?;
    store.check().map_err(|e| e.to_string())?;
    let objects = objects(&db)?;
    let mut damaged = 0;
    for (id, size) in &objects {
        if let Err(e) = store.verify(id, *size) {
            damaged += 1;
            let names: Vec<String> = db
                .run_blocking(|tx| {
                    let query = "SELECT name FROM nodes WHERE id IN (
                        SELECT node FROM versions WHERE object = ?1 UNION SELECT node FROM uses WHERE object = ?1)";
                    let mut query = tx.prepare(query)?;
                    Ok(query.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?)
                })
                .map_err(|e| format!("{e:?}"))?;
            println!("{e}: {}", if names.is_empty() { "(deleted)".into() } else { names.join(", ") });
        }
    }
    println!("{} of {} stored files are intact.", objects.len() - damaged, objects.len());
    if damaged > 0 { Err(format!("{damaged} are damaged")) } else { Ok(()) }
}

fn restore(config: &Config, name: Option<String>) -> Result<(), String> {
    crypto::self_test()?;
    let _lock = Lock::take(config)?;
    let database = config.database();
    if database.exists() {
        return Err(format!("{} exists. Move it away first", database.display()));
    }
    let id = Store::identify(&config.storage).map_err(|e| e.to_string())?;
    let store = Store::new(&config.storage, &id, MasterKeys::load(&config.master_key)?);
    let name = match name {
        Some(name) if !name.contains('/') => name,
        Some(_) => return Err("give the backup’s name, not a path".into()),
        None => store.backups().map_err(|e| e.to_string())?.pop().ok_or("there are no backups")?,
    };
    let temporary = database.with_extension("restoring");
    _ = std::fs::remove_file(&temporary);
    store.read_backup(&name, &temporary).map_err(|e| format!("{name}: {e}"))?;
    let db = db::Db::open(&temporary, None)?;
    db.run_blocking(|tx| {
        db::restored(tx)?;
        Entry::new(Event::RestoreBackup, &By::command()).saying(&name).save(tx)?;
        Ok(tx.query_row("PRAGMA integrity_check", (), |r| r.get::<_, String>(0))?)
    })
    .map_err(|e| format!("{name}: {e:?}"))
    .and_then(|state| if state == "ok" { Ok(()) } else { Err(format!("{name}: {state}")) })?;
    // Leave WAL mode's side files empty before the rename.
    db.copy_to(&database).map_err(|e| format!("{e:?}"))?;
    drop(db);
    for end in ["restoring", "restoring-wal", "restoring-shm"] {
        _ = std::fs::remove_file(database.with_extension(end));
    }
    println!("Restored {name}. Run “filgruvan verify” to check it against the stored files.");
    Ok(())
}

fn rotate_key(config: &Config) -> Result<(), String> {
    let _lock = Lock::take(config)?;
    let (db, store) = app::open(config)?;
    store.check().map_err(|e| e.to_string())?;
    let mut keys = MasterKeys::load(&config.master_key)?;
    keys.rotate();
    // Saved with both keys first: stopping at any point after this is safe,
    // and running it again finishes the job.
    keys.save(&config.master_key, true)?;
    let store = Store::new(&config.storage, &Store::identify(store.root()).map_err(|e| e.to_string())?, keys);
    let objects = objects(&db)?;
    let mut failed = 0;
    for (id, _) in &objects {
        if let Err(e) = store.rewrap(id) {
            eprintln!("{id}: {e}");
            failed += 1;
        }
    }
    for name in store.backups().map_err(|e| e.to_string())? {
        if let Err(e) = store.rewrap_backup(&name) {
            eprintln!("{name}: {e}");
            failed += 1;
        }
    }
    // Uploads under way are wrapped by the old key: they start again.
    let uploads: Vec<String> = db
        .run_blocking(|tx| {
            let mut query = tx.prepare("SELECT id FROM uploads")?;
            Ok(query.query_map((), |r| r.get(0))?.collect::<Result<_, _>>()?)
        })
        .map_err(|e| format!("{e:?}"))?;
    uploads.iter().try_for_each(|id| store.remove(id)).map_err(|e| e.to_string())?;
    db.run_blocking(|tx| {
        let key = db::token_key(tx, store.keys())?;
        db::save_token_key(tx, store.keys(), &key)?;
        let entry = Entry::new(Event::RotateKey, &By::command()).with("objects", objects.len());
        if failed > 0 { entry.failed("rewrap").with("failed", failed).save(tx)? } else { entry.save(tx)? }
        Ok(tx.execute("DELETE FROM uploads", ())?)
    })
    .map_err(|e| format!("{e:?}"))?;
    if failed > 0 {
        return Err(format!("{failed} files could not be rewrapped, so the old key was kept too"));
    }
    let mut keys = MasterKeys::load(&config.master_key)?;
    keys.retire_old();
    keys.save(&config.master_key, true)?;
    println!("{} files now use a new master key. Replace your offline copy of {}.", objects.len(), config.master_key.display());
    Ok(())
}
