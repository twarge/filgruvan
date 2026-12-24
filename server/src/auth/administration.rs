//! Administration is closed until someone opens it with their passkey.
//!
//! Being an administrator isn't enough: a stolen browser session would be one
//! too, and a Mac's or phone's sign-in lasts for months. So only browsers
//! administer, and only for some minutes after the provider asked for the
//! passkey again and said when. Devices never do. If the provider is away,
//! nobody does, except with commands at the server's own machine.

use super::*;

/// How long it stays open.
const OPEN: i64 = 10 * MINUTE;
/// How long a passkey for one action waits for that action.
const CONFIRMED: i64 = 2 * MINUTE;
/// Pocket ID takes a passkey from up to a minute ago for a new one, and its
/// clock may differ from this one by as much.
const JUST_NOW: i64 = 2 * MINUTE;
/// What a person made works on without them for so long. A device has to sign
/// in again after the same time.
pub const SPOKEN_FOR: i64 = 90 * DAY;

pub(super) const ONLY_BROWSERS: &str = "Administration is only open in a browser.";

/// What someone is on their way to the provider for, besides signing in.
#[derive(Clone)]
pub(super) struct Opening {
    session: String,
    user: String,
    begun: i64,
    /// The one action that this is to confirm, as `confirm` named it.
    confirms: Option<String>,
    /// Where to go afterwards.
    pub(super) return_to: String,
}

#[derive(Deserialize)]
pub(super) struct OpenQuery {
    #[serde(default)]
    return_to: String,
    confirm: Option<String>,
}

/// Off to the provider, for the passkey.
pub(super) async fn open(State(app): State<App>, session: Session, Query(q): Query<OpenQuery>) -> Result<Response> {
    if session.kind != "web" {
        return Err(Error::Forbidden(ONLY_BROWSERS));
    }
    if !app.config.reads_audit(&session.user) {
        return Err(Error::Forbidden(ADMINS));
    }
    if q.confirm.as_ref().is_some_and(|action| action.len() > 100 || action.chars().any(char::is_control)) {
        return Err(Error::Invalid("There is no such action.".into()));
    }
    let return_to = if is_local(&q.return_to) { q.return_to } else { "/admin".into() };
    let opening = Opening { session: session.id, user: session.user.id, begun: now(), confirms: q.confirm, return_to: return_to.clone() };
    match go(&app, Purpose::Administer(opening)).await {
        // Someone looks at this, so it is said on the page they come from.
        Err(e @ Error::Unavailable(_)) => {
            _ = e.into_response(); // Logs it.
            Ok(not_opened(&return_to, "unavailable"))
        }
        done => done,
    }
}

/// Back to where they came from, which says why it stays closed.
pub(super) fn not_opened(page: &str, reason: &str) -> Response {
    let and = if page.contains('?') { '&' } else { '?' };
    Redirect::to(&format!("{page}{and}not-opened={reason}")).into_response()
}

/// Whether what the provider says is about the same person, just now.
pub(super) async fn check(
    app: &App, headers: &HeaderMap, opening: &Opening, claims: &Claims, at: Option<i64>, stage: &mut &'static str,
) -> Result<()> {
    *stage = "other_session";
    let secret = read_cookie(app, headers, "filgruvan-session").ok_or(Error::SignedOut)?;
    let session = Session::find(app, secret).await?;
    if session.id != opening.session {
        return Err(Error::SignedOut);
    }
    *stage = "someone_else";
    let (id, subject) = (opening.user.clone(), claims.sub.clone());
    let query = "SELECT EXISTS (SELECT 1 FROM users WHERE id = ?1 AND subject = ?2)";
    if !app.db.run(move |tx| Ok(tx.query_row(query, (id, subject), |r| r.get(0))?)).await? {
        return Err(Error::SignedOut);
    }
    // Without a time, nobody knows that it asked.
    *stage = "no_fresh_passkey";
    let at = at.ok_or(Error::SignedOut)?.saturating_mul(1000);
    if at < opening.begun - JUST_NOW || at > now() + JUST_NOW {
        return Err(Error::SignedOut);
    }
    Ok(())
}

/// Opens it, now that `check` found nothing amiss.
pub(super) async fn opened(app: &App, opening: Opening, user: User, from: Origin, browser: String) -> Result<()> {
    let config = app.config.clone();
    app.db
        .run(move |tx| {
            // The provider may just have said that they no longer may.
            if !config.reads_audit(&Session::user(tx, &opening.session)?) {
                return Err(Error::Forbidden(ADMINS));
            }
            let until = now() + OPEN;
            tx.execute("INSERT OR REPLACE INTO opened (session, until) VALUES (?1, ?2)", (&opening.session, until))?;
            let from = Origin { via: Some("web".into()), client: Some(browser), session: Some(opening.session.clone()), ..from };
            let mut entry = Entry::new(Event::OpenAdministration, &By::user(&user.id, &user.name, from)).with("until", until);
            if let Some(action) = opening.confirms {
                let row = (&opening.session, &action, now() + CONFIRMED);
                tx.execute("INSERT OR REPLACE INTO confirmed (session, action, until) VALUES (?1, ?2, ?3)", row)?;
                entry = entry.with("confirms", &action).saying(action);
            }
            entry.save(tx)
        })
        .await
}

/// Until when administration is open for a session, if it is.
pub(super) fn open_until(db: &Connection, session: &str) -> rusqlite::Result<Option<i64>> {
    db.prepare_cached("SELECT until FROM opened WHERE session = ?1 AND until > ?2")?
        .query_row((session, now()), |r| r.get(0))
        .optional()
}

/// If the server's settings ask for it, takes the passkey that was given for
/// this one action. It is good for one time, and for nothing else.
pub fn confirm(db: &Connection, config: &Config, session: &Session, action: &str) -> Result<()> {
    if !config.sign_in.confirm_risky_actions {
        return Ok(());
    }
    let taken = "DELETE FROM confirmed WHERE session = ?1 AND action = ?2 AND until > ?3";
    if db.execute(taken, (&session.id, action, now()))? == 1 { Ok(()) } else { Err(Error::Unconfirmed(action.into())) }
}

/// Whether what someone made may go on working while they aren't here: public
/// links, and keys for the audit log. Not once the provider refused them, until
/// it vouches for them again.
pub fn vouched(db: &Connection, user: &str) -> Result<bool> {
    let mut query = db.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM users u WHERE u.id = ?1 AND u.seen_at > ?2
             AND NOT EXISTS (SELECT 1 FROM refused WHERE user = u.id)
             AND NOT EXISTS (SELECT 1 FROM scim_people WHERE subject = u.subject AND away))",
    )?;
    Ok(query.query_row((user, now() - SPOKEN_FOR), |r| r.get(0))?)
}

/// The provider refuses these people, as far as anyone can tell. `which` picks
/// them from `users`.
pub(super) fn refuse(db: &Connection, why: &str, which: &str, values: impl rusqlite::Params) -> Result<()> {
    let refuse = format!("INSERT OR IGNORE INTO refused (user, at, why) SELECT id, {}, '{why}' FROM users WHERE {which}", now());
    db.execute(&refuse, values)?;
    Ok(())
}

/// What no longer matters.
pub fn forget_old(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM before_restore WHERE at < ?1", [now() - DEVICE_SESSION])?;
    for table in ["opened", "confirmed"] {
        db.execute(&format!("DELETE FROM {table} WHERE until < ?1"), [now()])?;
    }
    Ok(())
}
