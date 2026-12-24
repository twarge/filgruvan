//! What can go wrong, as clients see it: `{"code": …, "message": …}`.

use crate::{model::Item, store::StoreError};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};

#[derive(Debug)]
pub enum Error {
    /// Not signed in, or no longer.
    SignedOut,
    /// The same, but not because anyone wanted it. A device keeps its files.
    SignInAgain,
    Forbidden(&'static str),
    /// An administrator who has to show their passkey first.
    AdminClosed,
    /// The same for this one action, which `auth::confirm` named.
    Unconfirmed(String),
    /// What is kept downloaded is up to each Mac here.
    KeepsNotSynced,
    NotFound,
    /// Not a public link that works now. Which of many reasons it has isn't said.
    NoLink,
    /// A public link that wants its password first.
    LinkLocked,
    WrongPassword,
    /// More than there is room for, from someone who isn't signed in.
    TooMany(&'static str),
    Invalid(String),
    /// It took days, or was never this person's.
    UploadGone,
    /// This part of it didn't stay as it was sent. The others are fine.
    PartDamaged(u64),
    /// Another item already has that name.
    NameTaken(Box<Item>),
    /// It isn't any more what it was when the client last looked.
    Changed,
    /// A folder was to go inside itself.
    Cycle,
    /// The cursor is from another time: list everything again.
    CursorExpired,
    OverQuota,
    StorageFull,
    /// Worth trying again later: the NAS or the identity provider is away.
    Unavailable(String),
    Internal(String),
}

/// Left on an answer that refuses something, for the audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    SignedOut,
    Forbidden,
    NotFound,
}

pub type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut => f.write_str("Sign in to continue."),
            Self::SignInAgain => f.write_str("Sign in again. The server was restored from a backup."),
            Self::Forbidden(why) => f.write_str(why),
            Self::AdminClosed => f.write_str("Use your passkey to open administration."),
            Self::Unconfirmed(_) => f.write_str("Use your passkey to confirm this."),
            Self::KeepsNotSynced => f.write_str("On this server, each Mac has its own choice of what to keep downloaded."),
            Self::NotFound => f.write_str("That item isn’t here any more, or isn’t shared with you."),
            Self::NoLink => f.write_str("This link doesn’t work. It may have expired or been turned off."),
            Self::LinkLocked => f.write_str("This link needs a password."),
            Self::WrongPassword => f.write_str("That isn’t the password."),
            Self::TooMany(what) => f.write_str(what),
            Self::Invalid(why) => f.write_str(why),
            Self::UploadGone => f.write_str("That upload is no longer there. Start it again."),
            Self::PartDamaged(part) => write!(f, "Part {part} of that upload was damaged. Send it again."),
            Self::NameTaken(item) => write!(f, "“{}” already exists here.", item.name),
            Self::Changed => f.write_str("It has changed since then."),
            Self::Cycle => f.write_str("A folder can’t go inside itself."),
            Self::CursorExpired => f.write_str("Too much has changed since then."),
            Self::OverQuota => f.write_str("This space has reached its storage limit."),
            Self::StorageFull => f.write_str("The server’s storage is full."),
            Self::Unavailable(_) => f.write_str("The server’s storage isn’t available right now."),
            Self::Internal(_) => f.write_str("Something went wrong on the server. Its log says what."),
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::QueryReturnedNoRows => Self::NotFound,
            e => Self::Internal(format!("database: {e}")),
        }
    }
}

impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Full => Self::StorageFull,
            StoreError::Unavailable(why) => Self::Unavailable(why),
            StoreError::Damaged(what) => Self::Internal(format!("storage: {what}")),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        use StatusCode as S;
        let (status, code) = match &self {
            Self::SignedOut => (S::UNAUTHORIZED, "signed_out"),
            Self::SignInAgain => (S::UNAUTHORIZED, "sign_in_again"),
            Self::Forbidden(_) => (S::FORBIDDEN, "forbidden"),
            Self::AdminClosed => (S::FORBIDDEN, "admin_closed"),
            Self::Unconfirmed(_) => (S::FORBIDDEN, "unconfirmed"),
            Self::KeepsNotSynced => (S::FORBIDDEN, "keeps_not_synced"),
            Self::NotFound => (S::NOT_FOUND, "not_found"),
            Self::NoLink => (S::NOT_FOUND, "no_link"),
            Self::LinkLocked => (S::FORBIDDEN, "link_locked"),
            Self::WrongPassword => (S::FORBIDDEN, "wrong_password"),
            Self::TooMany(_) => (S::TOO_MANY_REQUESTS, "too_many"),
            Self::Invalid(_) => (S::BAD_REQUEST, "invalid"),
            Self::UploadGone => (S::GONE, "upload_gone"),
            Self::PartDamaged(_) => (S::CONFLICT, "part_damaged"),
            Self::NameTaken(_) => (S::CONFLICT, "name_taken"),
            Self::Changed => (S::CONFLICT, "changed"),
            Self::Cycle => (S::CONFLICT, "cycle"),
            Self::CursorExpired => (S::GONE, "cursor_expired"),
            Self::OverQuota => (S::INSUFFICIENT_STORAGE, "over_quota"),
            Self::StorageFull => (S::INSUFFICIENT_STORAGE, "storage_full"),
            Self::Unavailable(why) => {
                tracing::warn!("unavailable: {why}");
                (S::SERVICE_UNAVAILABLE, "unavailable")
            }
            Self::Internal(why) => {
                tracing::error!("{why}");
                (S::INTERNAL_SERVER_ERROR, "internal")
            }
        };
        let refusal = match &self {
            Self::SignedOut | Self::SignInAgain => Some(Refusal::SignedOut),
            Self::Forbidden(_) | Self::AdminClosed => Some(Refusal::Forbidden),
            Self::NotFound => Some(Refusal::NotFound),
            _ => None,
        };
        let mut body = serde_json::json!({ "code": code, "message": self.to_string() });
        if let Self::NameTaken(item) = &self {
            body["item"] = serde_json::to_value(item).unwrap();
        }
        if let Self::Unconfirmed(action) = &self {
            body["action"] = action.as_str().into();
        }
        let mut response = (status, Json(body)).into_response();
        if let Some(refusal) = refusal {
            response.extensions_mut().insert(refusal);
        }
        response
    }
}
