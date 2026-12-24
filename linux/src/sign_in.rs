//! Signing in: in this computer's browser, or on any other computer with a
//! code to type in here. Either way it is only worth something to this
//! program, which keeps the other half (PKCE).

use crate::{
    account::{self, Account},
    crypto,
    error::{Error, Result},
    records,
    server::Server,
};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use serde::Deserialize;
use serde_json::json;
use std::{io::Write, path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::UnixDatagram,
};
use url::Url;

#[derive(Deserialize)]
struct Collected {
    token: String,
    user: Person,
}

#[derive(Deserialize)]
struct Person {
    name: String,
}

/// One attempt, with its own secrets.
pub struct Attempt {
    server: Server,
    verifier: String,
    state: String,
}

impl Attempt {
    pub fn new(server: Server) -> Self {
        Self { server, verifier: B64.encode(crypto::random::<32>()), state: crypto::new_id() }
    }

    /// Where to sign in. With `show`, the server shows a code at the end.
    pub fn address(&self, show: bool) -> Url {
        let challenge = B64.encode(crypto::sha256(self.verifier.as_bytes()));
        let name = rustix::system::uname().nodename().to_string_lossy().into_owned();
        let mut query = vec![("name", name.as_str()), ("state", &self.state), ("challenge", &challenge)];
        if show {
            query.push(("show", "1"));
        }
        self.server.url("/auth/device", &query)
    }

    /// The code in what a browser or someone hands over: the address that the
    /// browser was sent to, or a code as the server shows it.
    pub fn code_in(&self, text: &str) -> Option<String> {
        let text = text.trim();
        if let Ok(url) = Url::parse(text)
            && url.scheme() == "filgruvan"
        {
            let value = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
            // Another attempt's answer, or one that someone else began.
            return value("code").filter(|_| value("state").as_ref() == Some(&self.state));
        }
        let code: String = text.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
        (code.len() == 12).then_some(code)
    }

    /// Returns the token, and whose it is.
    pub async fn collect(&self, code: &str) -> Result<(String, String)> {
        let body = json!({ "code": code, "verifier": self.verifier });
        let got: Collected = self.server.call(hyper::Method::POST, "/auth/device/token", &body).await?;
        Ok((got.token, got.user.name))
    }
}

/// Whether a browser can be opened here, and leads back to this program.
fn has_browser() -> bool {
    let has_screen = ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    let is_known = account::applications().is_ok_and(|path| path.join("filer.desktop").exists());
    has_screen && is_known && std::env::var_os("SSH_CONNECTION").is_none()
}

/// What the browser starts at the end of a sign-in. Hands the address to the
/// `filer sign-in` that waits for it.
pub fn hand_over(address: &str) -> Result<()> {
    let sent = std::os::unix::net::UnixDatagram::unbound()?.send_to(address.as_bytes(), account::socket("filer-sign-in.sock")?);
    sent.map(drop).map_err(|_| Error::Stop("Nobody is waiting for this. Run “filer sign-in” again.".into()))
}

pub async fn sign_in(server: Server, by_code: bool) -> Result<(String, String)> {
    let attempt = Attempt::new(server);
    if !by_code && has_browser() {
        let path = account::socket("filer-sign-in.sock")?;
        _ = std::fs::remove_file(&path);
        let door = UnixDatagram::bind(&path)?;
        let address = attempt.address(false);
        let opened = std::process::Command::new("xdg-open").arg(address.as_str()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if opened.is_ok() {
            println!("Sign in with your browser. If none opens, stop this and use: filer sign-in --code");
            let mut data = vec![0; 4096];
            loop {
                let len = door.recv(&mut data).await?;
                if let Some(code) = attempt.code_in(&String::from_utf8_lossy(&data[..len])) {
                    _ = std::fs::remove_file(&path);
                    return attempt.collect(&code).await;
                }
            }
        }
    }
    println!("Open this address in a browser, on any computer, and sign in:\n\n  {}\n", attempt.address(true));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        print!("Then type in the code that it shows: ");
        std::io::stdout().flush()?;
        let line = lines.next_line().await?.ok_or_else(|| Error::Stop("No code was typed in.".into()))?;
        let Some(code) = attempt.code_in(&line) else {
            println!("That isn’t a code. It has 12 letters and digits.");
            continue;
        };
        match attempt.collect(&code).await {
            Err(e) if e.is("signed_out") => println!("The server doesn’t know that code. It works for ten minutes, and only for the address above."),
            done => return done,
        }
    }
}

/// A new session for an account whose folder is there already. Refused if
/// it is someone else's: their files would mix.
pub async fn renew(account: &Account, token: &str) -> Result<()> {
    let server = Server::new(account.address.clone(), Some(token.to_owned()))?;
    if !records::are_of(&account.records(), &server.own_space().await?)? {
        _ = server.call::<serde_json::Value>(hyper::Method::POST, "/auth/logout", &json!({})).await;
        let folder = account.folder.display();
        return Err(Error::Stop(format!("{folder} has the files of {}, and this is another account. Nothing was changed.", account.person)));
    }
    account.save_token(token)
}

/// Notes a new account, and makes its folder ready.
pub fn add(address: &Url, folder: &Path, person: &str, token: &str) -> Result<Account> {
    let folder_id = crate::disk::Disk::prepare(folder)?;
    let kept = Account::place(address)?;
    let account = Account { address: address.clone(), person: person.to_owned(), folder: folder.to_owned(), folder_id, ended: None, kept };
    account.save_token(token)?;
    account.save()?;
    Ok(account)
}
