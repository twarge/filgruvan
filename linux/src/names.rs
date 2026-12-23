//! Names, here and on the server.
//!
//! The server keeps names as a Mac would: in one form of Unicode, and two that
//! differ only in case are the same. Linux takes any bytes, up to 255.

use caseless::Caseless;
use std::ffi::{OsStr, OsString};
use unicode_normalization::UnicodeNormalization;

/// Where this client keeps what isn't to be seen, in the folder itself: a file
/// can only be swapped with another on the same disk.
pub const OWN: &str = ".filer";

/// Two names are the same to the server if this is. As its `name_key`.
pub fn key(name: &str) -> String {
    name.nfd().flat_map(char::to_lowercase).default_case_fold().nfd().collect()
}

/// The form in which the server keeps a name.
pub fn composed(name: &str) -> String {
    name.nfc().collect()
}

/// Whether something of this name stays in the folder it is put in.
pub fn is_safe(name: &str) -> bool {
    !(name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']))
}

/// The name on this disk of something on the server.
pub fn local(name: &str, id: &str) -> OsString {
    let id: String = id.chars().filter(char::is_ascii_alphanumeric).take(6).collect();
    if name == OWN {
        return format!("{OWN}~{id}").into();
    }
    if name.len() > 255 { fit(name, &format!("~{id}")).into() } else { name.into() }
}

/// The name with something added before its extension, shortened to what a
/// disk takes.
pub fn fit(name: &str, suffix: &str) -> String {
    let dot = name.rfind('.').filter(|dot| *dot > 0 && name.len() - dot < 60).unwrap_or(name.len());
    let (stem, extension) = name.split_at(dot);
    let mut stem = stem.to_owned();
    while stem.len() + suffix.len() + extension.len() > 255 && stem.pop().is_some() {}
    stem + suffix + extension
}

/// What a copy is called that couldn't keep its name, as the server does it.
pub fn conflicted(name: &str, person: &str, number: u32) -> String {
    let day = jiff::Zoned::now().date();
    let person = person.replace(['/', '\0'], "-");
    let number = if number > 1 { format!(" {number}") } else { String::new() };
    fit(name, &format!(" ({person}’s conflicted copy {day}){number}"))
}

/// Files that only mean something on this computer, or for a moment: what
/// editors and browsers leave beside a file while they are at it. The first
/// ones are the Mac app's.
pub fn stays_here(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    let starts = |marks: &[&str]| marks.iter().any(|mark| name.starts_with(mark));
    let ends = |marks: &[&str]| marks.iter().any(|mark| name.ends_with(mark));
    starts(&["~$", ".~lock.", ".goutputstream-", ".fuse_hidden", ".nfs0", ".#", ".Trash-"])
        || name.to_lowercase().ends_with(".nosync")
        || name == ".DS_Store"
        || ends(&[".part", ".crdownload", ".kate-swp"])
        || (name.starts_with('.') && ends(&[".swp", ".swo", ".swn", ".swx"]))
        || is_safe_save(&name)
}

/// As `Plan.txt.sb-1a2b3c4d-AbCdEf`: half of a save on a Mac.
fn is_safe_save(name: &str) -> bool {
    let Some((_, end)) = name.rsplit_once(".sb-") else { return false };
    let bytes = end.as_bytes();
    bytes.len() == 15 && bytes[8] == b'-' && bytes[..8].iter().all(u8::is_ascii_hexdigit) && bytes[9..].iter().all(u8::is_ascii_alphanumeric)
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, end)| end.to_lowercase()).unwrap_or_default()
}

/// Databases in the shape of a folder, and disks of other computers. Half of
/// one is worth nothing.
pub fn is_library(name: &str) -> bool {
    const LIBRARIES: &[&str] = &[
        "photoslibrary", "photolibrary", "migratedphotolibrary", "aplibrary", "musiclibrary", "tvlibrary", "imovielibrary",
        "theater", "fcpbundle", "fcpcache", "sparsebundle", "vmwarevm", "pvm", "utm", "backupbundle",
    ];
    LIBRARIES.contains(&extension(name).as_str())
}

/// Folders that a Mac takes for one document, whatever is installed there.
pub fn is_package(name: &str) -> bool {
    ["rtfd", "pages", "numbers", "key"].contains(&extension(name).as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_names_as_on_the_server() {
        for name in ["Readme", "STRASSE", "straße", "É", "e\u{301}", "ΣΑΣ", "ﬁ", "İ"] {
            assert_eq!(key(name), filgruvan::model::name_key(name), "{name}");
        }
        assert_eq!(key("README"), key("Readme"));
        assert_eq!(composed("e\u{301}"), "é");
    }

    #[test]
    fn long_names_are_shortened_but_keep_their_ending() {
        assert_eq!(local("a.txt", "0123456789"), "a.txt");
        let long = format!("{}.txt", "日".repeat(200));
        let short = local(&long, "0123456789").into_string().unwrap();
        assert!(short.len() <= 255 && short.ends_with("~012345.txt"), "{short}");
        assert_eq!(local(".filer", "0123456789"), ".filer~012345");
        assert!(conflicted(&long, "Ann Berg", 2).len() <= 255);
        assert!(conflicted(".profile", "Ann", 1).starts_with(".profile (Ann’s conflicted copy 2"));
    }

    #[test]
    fn what_stays_here() {
        for name in ["~$a.docx", ".~lock.a.odt#", "x.nosync", ".a.txt.swp", "film.mkv.part", "a.rtf.sb-1a2b3c4d-AbCdEf", ".#a"] {
            assert!(stays_here(OsStr::new(name)), "{name}");
        }
        for name in ["a~", "swp", "a.swp", "part", "a.sb-1", ".profile"] {
            assert!(!stays_here(OsStr::new(name)), "{name}");
        }
        assert!(!is_safe("..") && !is_safe("a/b") && !is_safe("") && is_safe("..a"));
    }
}
