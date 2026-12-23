//! A whole Filgruvan to try on this machine, with a stand-in for Pocket ID
//! that lets you be anyone: `cargo run --example dev`. Its files are in
//! `target/dev`, or in a folder named after `--`; delete it to start over.
//! A port after that is for a second one beside it. The stand-in gets the next.
//! After that, `apart` has each Mac choose for itself what to keep downloaded.

#[path = "../tests/support/idp.rs"]
#[allow(dead_code)]
mod idp;

use filgruvan::{app, config::Config, db::Db, keys::MasterKeys, reader, serve, store::Store};
use std::{fs, os::unix::{fs::PermissionsExt, net::UnixListener}, path::Path};

#[tokio::main]
async fn main() -> Result<(), String> {
    tracing_subscriber::fmt().with_env_filter("info").with_target(false).init();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(std::env::args().nth(1).unwrap_or("target/dev".into()));
    let port: u16 = std::env::args().nth(2).map_or(Ok(8443), |p| p.parse()).map_err(|_| "That isn’t a port.")?;
    let synced = std::env::args().nth(3).is_none_or(|p| p != "apart");
    let people: &[(&str, &[&str])] =
        &[("Ann Berg", &["filgruvan-users", "filgruvan-admins"]), ("Bob Lind", &["filgruvan-users", "design"]),
          ("Cleo Dahl", &["filgruvan-users"]), ("Eve Strand", &["family"])];
    let idp = idp::Idp::start(port + 1, people).await;
    fs::create_dir_all(dir.join("nas")).map_err(|e| e.to_string())?;
    fs::write(dir.join("secret"), idp::SECRET).map_err(|e| e.to_string())?;
    fs::set_permissions(dir.join("secret"), fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    // Here the documents are your own, so what reads them may be this program.
    // For PDF it needs Poppler's pdftotext. The path may not be long.
    let socket = std::env::temp_dir().join(format!("filgruvan-{port}.sock"));
    _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).map_err(|e| e.to_string())?;
    std::thread::spawn(move || listener.incoming().flatten().for_each(|asked| _ = reader::answer(&asked, &asked)));
    let settings = format!(
        "public_url = \"http://localhost:{port}\"\nlisten = \"127.0.0.1:{port}\"\ndata = \"data\"\nstorage = \"nas\"\n\
         master_key = \"master.key\"\ndesktop_and_documents = \"suggest\"\nrequire_fips = false\n\
         sync_kept_folders = {synced}\ndocument_reader = {socket:?}\n[sign_in]\nissuer = \"{}\"\nclient_id = \"{}\"\n\
         client_secret_file = \"secret\"\nuser_group = \"filgruvan-users\"\nadmin_group = \"filgruvan-admins\"\n",
        idp.issuer,
        idp::CLIENT
    );
    fs::write(dir.join("filgruvan.toml"), settings).map_err(|e| e.to_string())?;
    let config = Config::load(&dir.join("filgruvan.toml"))?;
    let lock = app::Lock::take(&config)?;
    if !config.database().exists() {
        MasterKeys::generate().save(&config.master_key, false)?;
        let store = Store::init(&config.storage).map_err(|e| e.to_string())?;
        Db::open(&config.database(), Some(&store))?;
    }
    println!("Open http://localhost:{port}");
    serve::serve(app::start(config, lock)?, async { _ = tokio::signal::ctrl_c().await }).await
}
