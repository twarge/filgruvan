//! `filgruvan.toml`. `filgruvan.example.toml` explains each setting.

use serde::{Deserialize, Serialize};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};
use url::Url;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub public_url: Url,
    pub listen: SocketAddr,
    /// Where the database lives: a local disk, never the NAS.
    pub data: PathBuf,
    /// The mounted NAS share.
    pub storage: PathBuf,
    pub master_key: PathBuf,
    pub tls: Option<TlsFiles>,
    pub sign_in: SignIn,
    /// Whether Macs may keep their Desktop and Documents folders here.
    #[serde(default)]
    pub desktop_and_documents: Offer,
    #[serde(default)]
    pub retention: Retention,
    /// Refuse to start on Linux unless OpenSSL is in FIPS mode.
    #[serde(default = "yes")]
    pub require_fips: bool,
    /// Timelines also tell what happened to a file where its reader can't see.
    #[serde(default)]
    pub full_timelines: bool,
    /// Whether people who may only view a folder also see earlier versions, and
    /// what was deleted from it.
    #[serde(default)]
    pub viewers_see_past: bool,
    /// Whether what someone keeps downloaded is the same on all their Macs. If
    /// not, each Mac keeps a list of its own.
    #[serde(default = "yes")]
    pub sync_kept_folders: bool,
    /// The socket of what takes the text out of documents, for the search.
    #[serde(default = "reader_socket")]
    pub document_reader: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TlsFiles {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    /// Pocket ID's address, exactly as its `APP_URL`.
    pub issuer: String,
    pub client_id: String,
    pub client_secret_file: PathBuf,
    /// Only members of this group, or of the next, may sign in.
    pub user_group: String,
    pub admin_group: String,
    /// Members of this one may also read the audit log. Administrators always may.
    #[serde(default)]
    pub audit_group: Option<String>,
    /// Whether an administrator's passkey is asked for again before each action
    /// that does much harm in the wrong hands, see `auth::confirm`.
    #[serde(default)]
    pub confirm_risky_actions: bool,
}

impl SignIn {
    pub fn admits(&self, groups: &[String]) -> bool {
        groups.iter().any(|group| *group == self.user_group || *group == self.admin_group)
    }

    pub fn is_admin(&self, groups: &[String]) -> bool {
        groups.contains(&self.admin_group)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Offer {
    #[default]
    Off,
    Allow,
    /// The app also tells people once that they can.
    Suggest,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Retention {
    /// Versions kept of each file.
    pub versions: usize,
    pub trash_days: u32,
    /// How long an encrypted file outlives its deletion, so that a restored
    /// backup of the database still finds it.
    pub purge_days: u32,
    /// Hourly backups of the database kept on the NAS.
    pub backups: usize,
    pub audit_days: u32,
}

impl Default for Retention {
    fn default() -> Self {
        Self { versions: 50, trash_days: 30, purge_days: 7, backups: 72, audit_days: 365 }
    }
}

fn yes() -> bool {
    true
}

fn reader_socket() -> PathBuf {
    crate::reader::SOCKET.into()
}

/// Plain HTTP is only for what stays on one machine.
pub fn is_local(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let mut config: Self = toml::from_str(&fs::read_to_string(path).map_err(|e| at(&e))?).map_err(|e| at(&e))?;
        let folder = path.parent().unwrap_or(Path::new("."));
        for file in [&mut config.data, &mut config.storage, &mut config.master_key, &mut config.sign_in.client_secret_file, &mut config.document_reader]
        {
            *file = folder.join(&*file);
        }
        if let Some(tls) = &mut config.tls {
            tls.certificate = folder.join(&tls.certificate);
            tls.key = folder.join(&tls.key);
        }
        config.check().map_err(|e| at(&e))?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        if self.tls.is_none() && !self.listen.ip().is_loopback() {
            return Err("without [tls], the server may only listen on 127.0.0.1 or [::1]".into());
        }
        let issuer = Url::parse(&self.sign_in.issuer).map_err(|e| format!("sign_in.issuer: {e}"))?;
        for (name, url) in [("public_url", &self.public_url), ("sign_in.issuer", &issuer)] {
            if url.scheme() != "https" && !is_local(url) {
                return Err(format!("{name} must be an https address"));
            }
        }
        if self.public_url.path() != "/" || self.public_url.query().is_some() {
            return Err("public_url must be a whole host, without a path".into());
        }
        if self.sign_in.user_group.is_empty() || self.sign_in.admin_group.is_empty() {
            return Err("sign_in.user_group and sign_in.admin_group must both be named".into());
        }
        if self.master_key.starts_with(&self.storage) || self.data.starts_with(&self.storage) {
            return Err("the master key and the database must not be kept on the NAS".into());
        }
        if self.retention.versions == 0 || self.retention.backups == 0 {
            return Err("retention must keep at least one version and one backup".into());
        }
        if self.retention.audit_days == 0 {
            return Err("retention.audit_days must be at least 1".into());
        }
        Ok(())
    }

    pub fn may_audit(&self, is_admin: bool, groups: &[String]) -> bool {
        is_admin || self.sign_in.audit_group.as_ref().is_some_and(|group| !group.is_empty() && groups.contains(group))
    }

    pub fn reads_audit(&self, user: &crate::model::User) -> bool {
        self.may_audit(user.is_admin, &user.groups)
    }

    /// The settings that change what people may do or how long things are
    /// kept, for the audit log. No keys, and nothing of where they are.
    pub fn policy(&self) -> serde_json::Map<String, serde_json::Value> {
        let Retention { versions, trash_days, purge_days, backups, audit_days } = self.retention;
        let SignIn { issuer, user_group, admin_group, audit_group, confirm_risky_actions, .. } = &self.sign_in;
        let all = serde_json::json!({
            "public_url": self.public_url, "tls": self.tls.is_some(), "require_fips": self.require_fips,
            "issuer": issuer, "user_group": user_group, "admin_group": admin_group, "audit_group": audit_group,
            "confirm_risky_actions": confirm_risky_actions,
            "desktop_and_documents": self.desktop_and_documents, "full_timelines": self.full_timelines,
            "viewers_see_past": self.viewers_see_past, "sync_kept_folders": self.sync_kept_folders, "versions": versions, "trash_days": trash_days,
            "purge_days": purge_days, "backups": backups, "audit_days": audit_days,
        });
        if let serde_json::Value::Object(all) = all { all } else { unreachable!() }
    }

    pub fn database(&self) -> PathBuf {
        self.data.join("filgruvan.db")
    }

    /// An absolute address on this server.
    pub fn url(&self, path: &str) -> String {
        self.public_url.join(path).unwrap().into()
    }

    pub fn is_https(&self) -> bool {
        self.public_url.scheme() == "https"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_a_good_start() {
        let config = Config::load(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/filgruvan.example.toml"))).unwrap();
        assert!(config.require_fips && config.tls.is_some() && config.is_https());
        assert!(!config.full_timelines && !config.viewers_see_past && !config.sign_in.confirm_risky_actions);
        // It says that these are what they are anyway.
        assert_eq!(format!("{:?}", config.retention), format!("{:?}", Retention::default()));
        assert_eq!(config.desktop_and_documents, Offer::default());
        assert!(config.sync_kept_folders && config.document_reader == reader_socket());
    }
}
