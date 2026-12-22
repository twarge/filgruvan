//! Just enough of the ZIP format to download a package from the web: nothing
//! compressed, so that the length is known before it begins, and with the bits
//! that a Mac needs to make it whole again.

use crate::model::{Kind, package::Entry};

pub struct Member {
    name: String,
    mode: u16,
    modified: Option<i64>,
    pub size: u64,
    at: u64,
}

const LOCAL: u64 = 30;
const LOCAL_EXTRA: u64 = 20;
const CENTRAL: u64 = 46;
const CENTRAL_EXTRA: u64 = 28;
const END: u64 = 56 + 20 + 22;

/// The archive's members, with `top` as the folder they are in, and its length.
/// The first is that folder; the others are in the order of `entries`.
pub fn plan(top: &str, entries: &[Entry]) -> (Vec<Member>, u64) {
    let mut at = 0;
    let mut add = |name: String, mode, modified, size| {
        let member = Member { name, mode, modified, size, at };
        at += LOCAL + LOCAL_EXTRA + member.name.len() as u64 + size;
        member
    };
    let mut members = vec![add(format!("{top}/"), 0o040755, None, 0)];
    for e in entries {
        let (end, mode, size) = match e.kind {
            Kind::Folder => ("/", 0o040755, 0),
            Kind::Link => ("", 0o120755, e.target.as_deref().unwrap_or("").len() as u64),
            _ if e.executable => ("", 0o100755, e.size),
            _ => ("", 0o100644, e.size),
        };
        members.push(add(format!("{top}/{}{end}", e.path), mode, e.details.modified, size));
    }
    let central: u64 = members.iter().map(|m| CENTRAL + CENTRAL_EXTRA + m.name.len() as u64).sum();
    (members, at + central + END)
}

/// The older fields can't hold what is above 4 GB, so all of it is in the
/// newer ones, and these say so.
const ELSEWHERE: u32 = u32::MAX;

/// What comes before a member's contents.
pub fn header(m: &Member, crc: u32) -> Vec<u8> {
    let mut out = vec![];
    put4(&mut out, 0x04034b50);
    common(&mut out, m, crc, LOCAL_EXTRA as u16);
    out.extend(m.name.as_bytes());
    put2(&mut out, 1);
    put2(&mut out, 16);
    put8(&mut out, m.size);
    put8(&mut out, m.size);
    out
}

fn common(out: &mut Vec<u8>, m: &Member, crc: u32, extra: u16) {
    let (date, time) = dos_time(m.modified);
    put2(out, 45); // The version that can read it.
    put2(out, 1 << 11); // Names are in UTF-8.
    put2(out, 0); // Not compressed.
    put2(out, time);
    put2(out, date);
    put4(out, crc);
    put4(out, ELSEWHERE);
    put4(out, ELSEWHERE);
    put2(out, m.name.len() as u16);
    put2(out, extra);
}

/// What comes after them all.
pub fn directory(members: &[Member], crcs: &[u32]) -> Vec<u8> {
    let mut out = vec![];
    for (m, crc) in members.iter().zip(crcs) {
        put4(&mut out, 0x02014b50);
        put2(&mut out, 3 << 8 | 45); // Made on Unix, so the mode counts.
        common(&mut out, m, *crc, CENTRAL_EXTRA as u16);
        put2(&mut out, 0);
        put2(&mut out, 0);
        put2(&mut out, 0);
        put4(&mut out, (m.mode as u32) << 16);
        put4(&mut out, ELSEWHERE);
        out.extend(m.name.as_bytes());
        put2(&mut out, 1);
        put2(&mut out, 24);
        put8(&mut out, m.size);
        put8(&mut out, m.size);
        put8(&mut out, m.at);
    }
    let length = out.len() as u64;
    let start = members.last().map_or(0, |m| m.at + LOCAL + LOCAL_EXTRA + m.name.len() as u64 + m.size);
    let count = members.len() as u64;
    put4(&mut out, 0x06064b50);
    put8(&mut out, 44);
    put2(&mut out, 3 << 8 | 45);
    put2(&mut out, 45);
    put4(&mut out, 0);
    put4(&mut out, 0);
    put8(&mut out, count);
    put8(&mut out, count);
    put8(&mut out, length);
    put8(&mut out, start);
    put4(&mut out, 0x07064b50);
    put4(&mut out, 0);
    put8(&mut out, start + length);
    put4(&mut out, 1);
    put4(&mut out, 0x06054b50);
    put4(&mut out, 0);
    put2(&mut out, u16::MAX);
    put2(&mut out, u16::MAX);
    put4(&mut out, ELSEWHERE);
    put4(&mut out, ELSEWHERE);
    put2(&mut out, 0);
    out
}

fn put2(out: &mut Vec<u8>, n: u16) {
    out.extend(n.to_le_bytes());
}
fn put4(out: &mut Vec<u8>, n: u32) {
    out.extend(n.to_le_bytes());
}
fn put8(out: &mut Vec<u8>, n: u64) {
    out.extend(n.to_le_bytes());
}

/// The format has no time zones, nor anything before 1980.
fn dos_time(ms: Option<i64>) -> (u16, u16) {
    let time = ms.and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok());
    let Some(t) = time.map(|t| t.to_zoned(jiff::tz::TimeZone::system())).filter(|t| (1980..2107).contains(&t.year())) else {
        return (1 << 5 | 1, 0);
    };
    let date = (t.year() as u16 - 1980) << 9 | (t.month() as u16) << 5 | t.day() as u16;
    (date, (t.hour() as u16) << 11 | (t.minute() as u16) << 5 | (t.second() / 2) as u16)
}

/// CRC-32, as ZIP wants it.
#[derive(Clone, Copy)]
pub struct Crc(u32);

impl Default for Crc {
    fn default() -> Self {
        Self(!0)
    }
}

impl Crc {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let (mut c, mut bit) = (i as u32, 0);
            while bit < 8 {
                c = if c & 1 == 1 { 0xEDB88320 ^ c >> 1 } else { c >> 1 };
                bit += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };

    pub fn add(&mut self, data: &[u8]) {
        self.0 = data.iter().fold(self.0, |c, b| Self::TABLE[(c as u8 ^ b) as usize] ^ c >> 8);
    }

    pub fn value(self) -> u32 {
        !self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_the_usual_one() {
        let mut crc = Crc::default();
        crc.add(b"1234");
        crc.add(b"56789");
        assert_eq!(crc.value(), 0xCBF43926);
    }
}
