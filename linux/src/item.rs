//! What the server says and hears, as in the Mac app's `Item.swift`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Space,
    Folder,
    File,
    Link,
    /// A folder that is one document to a Mac. It changes as a whole.
    Package,
}

impl Kind {
    /// Whether other items can be in it.
    pub fn is_folder(self) -> bool {
        matches!(self, Self::Space | Self::Folder)
    }

    /// Whether it has contents that are sent and fetched.
    pub fn has_contents(self) -> bool {
        matches!(self, Self::File | Self::Package)
    }
}

/// What this client needs to know of an item. The server says more.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    /// None at the top.
    pub parent: Option<String>,
    pub name: String,
    pub kind: Kind,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub executable: bool,
    pub content_rev: i64,
    /// Goes with its name, place and all else that isn't contents.
    #[serde(default)]
    pub meta_rev: i64,
    /// Milliseconds since 1970.
    pub modified: i64,
    pub trashed: Option<i64>,
    pub role: String,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub is_share: bool,
    /// Tells its contents from others, if the server knows.
    pub hash: Option<String>,
    /// The hash of the second stream of contents that some Mac files have.
    pub fork: Option<String>,
    pub target: Option<String>,
}

impl Item {
    pub fn is_editable(&self) -> bool {
        self.role == "editor"
    }
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub items: Vec<Item>,
    #[serde(default)]
    pub next: Option<String>,
    /// Only with what is at the top.
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Changes {
    pub changed: Vec<Item>,
    pub deleted: Vec<String>,
    pub cursor: String,
    pub more: bool,
}

#[derive(Debug, Deserialize)]
pub struct Committed {
    pub item: Item,
    pub conflict_copy: Option<Item>,
    /// Asked about again, the server tells of the item as it was saved then,
    /// and that someone has saved it since.
    #[serde(default)]
    pub refresh: bool,
}

/// An upload that is complete, but not yet anyone's contents.
#[derive(Debug, Deserialize)]
pub struct Sent {
    pub id: String,
    pub hash: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Received {
    pub received: Vec<u64>,
}

/// Something in a package.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// From the top of the package, with `/` between names.
    pub path: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_hash: Option<String>,
    #[serde(default)]
    pub executable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    /// What only a Mac makes sense of. It is passed on as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub item: Item,
    pub entries: Vec<Entry>,
}
