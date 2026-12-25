//! What administrators decide about agents. What agents then do is in `mcp`,
//! and how someone connects one in `auth::agents`.

use super::{Admin, mcp};
use crate::{
    app::App,
    audit::Event,
    auth::{self, Session, agents as oauth, end_sessions},
    crypto::new_id,
    error::{Error, Result},
    model::{
        agents::{self, Client, Rules},
        labels,
    },
};
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::{get, post},
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Agents on the list. Nobody could look through more of them.
const MOST: usize = 50;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/admin/agents", get(overview).put(set))
        .route("/api/admin/agents/clients", post(add).delete(remove))
}

fn told(db: &Connection) -> Result<Value> {
    let mut query = db.prepare_cached("SELECT s.id, n.name FROM spaces s JOIN nodes n ON n.id = s.id WHERE s.owner IS NULL ORDER BY n.name_key")?;
    let spaces = query.query_map((), |r| Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)? })))?;
    let spaces = spaces.collect::<rusqlite::Result<Vec<_>>>()?;
    let connected: i64 = db.query_row("SELECT count(*) FROM agents", (), |r| r.get(0))?;
    let rules = agents::rules(db)?;
    // Also one that is barred and that nothing has any more.
    let labels = &labels::every(db)? | &rules.barred;
    Ok(json!({ "rules": rules, "spaces": spaces, "labels": labels, "tools": mcp::about_tools(), "connected": connected }))
}

async fn overview(State(app): State<App>, _: Admin) -> Result<Json<Value>> {
    app.db.run(|tx| told(tx)).await.map(Json)
}

/// Changes the rules, with a passkey for just that if they get looser and the
/// server asks for one.
async fn change(
    app: &App, session: Session, work: impl FnOnce(&Connection, &mut Rules) -> Result<()> + Send + 'static,
) -> Result<Json<Value>> {
    let config = app.config.clone();
    let change = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        let was = agents::rules(tx)?;
        let mut new = was.clone();
        work(tx, &mut new)?;
        if new.loosen(&was) {
            auth::confirm(tx, &config, &session, "set_agents")?;
        }
        agents::set_rules(tx, &session.by(), &new)?;
        // An agent that is off the list is gone, and isn't back when it is on it again.
        for client in was.clients.iter().filter(|client| new.client(&client.id).is_none()) {
            let which = "kind = 'agent' AND id IN (SELECT id FROM agents WHERE client = ?1)";
            end_sessions(tx, &session.by(), Event::EndSession, Some("agent_removed"), which, [&client.id])?;
        }
        told(tx)
    };
    app.db.run(change).await.map(Json)
}

#[derive(Deserialize)]
struct Settings {
    on: bool,
    words: bool,
    without: BTreeSet<String>,
    spaces: BTreeSet<String>,
    barred: BTreeSet<String>,
}

async fn set(State(app): State<App>, Admin(session): Admin, Json(q): Json<Settings>) -> Result<Json<Value>> {
    let work = move |tx: &Connection, rules: &mut Rules| {
        let mut is_shared = tx.prepare_cached("SELECT EXISTS (SELECT 1 FROM spaces WHERE id = ?1 AND owner IS NULL)")?;
        let mut spaces = BTreeSet::new();
        for id in q.spaces {
            // One that was deleted meanwhile is left out.
            if is_shared.query_row([&id], |r| r.get(0))? {
                spaces.insert(id);
            }
        }
        *rules = Rules { on: q.on, words: q.words, without: q.without, spaces, barred: q.barred, clients: std::mem::take(&mut rules.clients) };
        Ok(())
    };
    change(&app, session, work).await
}

#[derive(Deserialize)]
struct NewClient {
    /// Of what it says about itself. Or else what follows.
    address: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    redirects: Vec<String>,
}

async fn add(State(app): State<App>, Admin(session): Admin, Json(q): Json<NewClient>) -> Result<Json<Value>> {
    let refuse = |why: String| Err(Error::Invalid(why));
    let client = if let Some(address) = q.address {
        let address = address.trim().to_owned();
        if let Err(why) = oauth::describes(&address) {
            return refuse(why.into());
        }
        match oauth::ask_about(&app, &address).await {
            Ok(name) => Client { id: address, name, redirects: vec![] },
            Err(why) => return refuse(format!("The agent at that address can’t be added: {why}.")),
        }
    } else {
        let name: String = q.name.trim().chars().filter(|c| !c.is_control()).take(80).collect();
        let redirects: Vec<String> = q.redirects.iter().map(|to| to.trim().to_owned()).filter(|to| !to.is_empty()).collect();
        if name.is_empty() {
            return refuse("Give the agent a name.".into());
        }
        if redirects.is_empty() || redirects.len() > 10 || !redirects.iter().all(|to| oauth::is_way_back(to)) {
            return refuse("Say where the agent has people sent back to: an https:// address, or http://localhost with a path.".into());
        }
        Client { id: new_id(), name, redirects }
    };
    let work = move |_: &Connection, rules: &mut Rules| {
        if rules.client(&client.id).is_some() {
            return Err(Error::Invalid("That agent is on the list already.".into()));
        }
        if rules.clients.len() >= MOST {
            return Err(Error::Invalid(format!("There can be {MOST} agents on the list at most.")));
        }
        rules.clients.push(client);
        Ok(())
    };
    change(&app, session, work).await
}

#[derive(Deserialize)]
struct Which {
    id: String,
}

async fn remove(State(app): State<App>, Admin(session): Admin, Query(q): Query<Which>) -> Result<Json<Value>> {
    let work = move |_: &Connection, rules: &mut Rules| {
        let before = rules.clients.len();
        rules.clients.retain(|client| client.id != q.id);
        if rules.clients.len() == before { Err(Error::NotFound) } else { Ok(()) }
    };
    change(&app, session, work).await
}
