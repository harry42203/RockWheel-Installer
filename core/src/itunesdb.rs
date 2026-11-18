//! The iPod's name, for the device card: the title of the master playlist
//! in `iPod_Control/iTunes/iTunesDB`, which Finder and iTunes write when
//! they sync and RockWheel shows atop its own main menu. Read as the user,
//! without opening the disk; nothing else depends on it.
//!
//! The walk is the firmware's (`apps/itunesdb.c`, `read_device_name()`, and
//! `apps/mh_walk.h`), as libgpod lays the file out: the `mhbd`, its `mhsd`
//! of playlists (type 2), that one's `mhlp`, its first `mhyp` if hidden (the
//! master), and that one's `mhod` of type 1, a UTF-16LE string. Every record
//! must lie within its parent, after the parent's header, and its own header
//! within it; each step is a seek and a read of a header, so a file of any
//! size costs a few hundred bytes. Counts from the file are capped, nothing
//! recurses, and a file that doesn't follow the layout has no name.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const ITUNESDB: &str = "iPod_Control/iTunes/iTunesDB";
/// A real one is about 2 KB a song: 27 MB for 13,000
pub const MAX_FILE: u64 = 256 << 20;
/// mhbd's sections looked at before the playlists': real files have 5
const MAX_SECTIONS: u32 = 32;
/// The master playlist's mhods looked at before its title's
const MAX_MHODS: u32 = 64;
/// The name's bytes read: 255 UTF-16 code units
const MAX_NAME_BYTES: u32 = 510;

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Where a record or header `len` bytes long from `pos` ends: only if it is
/// longer than nothing and ends no further than `end`
fn next_record(pos: u64, len: u32, end: u64) -> Option<u64> {
    let len = u64::from(len);
    (len >= 1 && pos <= end && len <= end - pos).then_some(pos + len)
}

/// The end of the record at `pos` whose first 12 bytes are `h`: by its total
/// length at 8, within `end`, with its header's length at 4 within that
fn record_end(pos: u64, h: &[u8], end: u64) -> Option<u64> {
    let next = next_record(pos, le32(h, 8), end)?;
    next_record(pos, le32(h, 4), next)?;
    Some(next)
}

/// `buf.len()` bytes at `pos`, all before `end`, starting with `tag`
fn header<R: Read + Seek>(r: &mut R, pos: u64, end: u64, tag: &[u8; 4], buf: &mut [u8]) -> Option<()> {
    next_record(pos, buf.len() as u32, end)?;
    r.seek(SeekFrom::Start(pos)).ok()?;
    r.read_exact(buf).ok()?;
    (&buf[..4] == tag).then_some(())
}

/// The master playlist's title in an iTunesDB of `len` bytes, if it has one
pub fn name_from<R: Read + Seek>(r: &mut R, len: u64) -> Option<String> {
    let mut h = [0u8; 44];
    header(r, 0, len, b"mhbd", &mut h[..24])?;
    let sections = le32(&h, 20);
    let mut end = record_end(0, &h, len)?;
    let mut pos = next_record(0, le32(&h, 4), end)?;

    // the section of playlists
    let mut found = false;
    for _ in 0..sections.min(MAX_SECTIONS) {
        header(r, pos, end, b"mhsd", &mut h[..16])?;
        let next = record_end(pos, &h, end)?;
        if le32(&h, 12) == 2 {
            end = next;
            found = true;
            break;
        }
        pos = next;
    }
    if !found {
        return None;
    }
    pos = next_record(pos, le32(&h, 4), end)?;
    // the list: its header only (its 8 is a count, not a length)
    header(r, pos, end, b"mhlp", &mut h[..16])?;
    pos = next_record(pos, le32(&h, 4), end)?;

    // the first playlist, if it's the hidden one
    header(r, pos, end, b"mhyp", &mut h[..44])?;
    if le32(&h, 20) == 0 {
        return None;
    }
    let mhods = le32(&h, 12);
    end = record_end(pos, &h, end)?;
    pos = next_record(pos, le32(&h, 4), end)?;

    for _ in 0..mhods.min(MAX_MHODS) {
        header(r, pos, end, b"mhod", &mut h[..40])?;
        let next = record_end(pos, &h, end)?;
        if le32(&h, 12) == 1 {
            // as many bytes as it says, within its record
            let total = le32(&h, 8);
            let size = if total > 40 { le32(&h, 28).min(total - 40) } else { 0 };
            return title(r, pos + 40, size);
        }
        pos = next;
    }
    None
}

/// The UTF-16LE string of `size` bytes at `pos`, at most MAX_NAME_BYTES of
/// it, as a name to show: None if it isn't UTF-16 or is only blanks
fn title<R: Read + Seek>(r: &mut R, pos: u64, size: u32) -> Option<String> {
    let cut = size > MAX_NAME_BYTES;
    let mut bytes = vec![0u8; (size.min(MAX_NAME_BYTES) & !1) as usize];
    r.seek(SeekFrom::Start(pos)).ok()?;
    r.read_exact(&mut bytes).ok()?;
    let mut units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    // cut short: not half of a pair
    if cut && units.last().is_some_and(|u| (0xd800..0xdc00).contains(u)) {
        units.pop();
    }
    let text = char::decode_utf16(units).collect::<Result<String, _>>().ok()?;
    // a line break or another control character would only show as a gap
    let name: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(name)
}

/// The name of the iPod whose music volume is mounted at `root`: a plain
/// file, opened as `sysinfo` opens its own
pub fn read_name(root: &Path) -> Option<String> {
    let mut f = crate::sysinfo::open_plain(&root.join(ITUNESDB))?;
    let len = f.metadata().ok()?.len();
    if len > MAX_FILE {
        return None;
    }
    name_from(&mut std::io::BufReader::with_capacity(4096, &mut f), len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A record: `tag`, its header `hlen` long with the given fields, its
    /// total length at 8 unless a field sets 8, then `body`
    fn rec(tag: &[u8; 4], hlen: usize, fields: &[(usize, u32)], body: &[u8]) -> Vec<u8> {
        let mut v = vec![0u8; hlen];
        v[..4].copy_from_slice(tag);
        v[4..8].copy_from_slice(&(hlen as u32).to_le_bytes());
        v[8..12].copy_from_slice(&((hlen + body.len()) as u32).to_le_bytes());
        for &(at, x) in fields {
            v[at..at + 4].copy_from_slice(&x.to_le_bytes());
        }
        v.extend_from_slice(body);
        v
    }

    fn string_mhod(kind: u32, text: &str) -> Vec<u8> {
        let s: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut tail = vec![0u8; 16];
        tail[0..4].copy_from_slice(&1u32.to_le_bytes());
        tail[4..8].copy_from_slice(&(s.len() as u32).to_le_bytes());
        tail.extend_from_slice(&s);
        rec(b"mhod", 24, &[(12, kind)], &tail)
    }

    /// An iTunesDB as Finder lays it out: tracks, then playlists whose first
    /// is the master, given its mhods
    fn db_with(hidden: u32, mhods: &[Vec<u8>]) -> Vec<u8> {
        let tracks = rec(b"mhsd", 96, &[(12, 1)], &rec(b"mhlt", 92, &[(8, 0)], &[]));
        let body: Vec<u8> = mhods.concat();
        let master = rec(b"mhyp", 108, &[(12, mhods.len() as u32), (20, hidden)], &body);
        let other = rec(b"mhyp", 108, &[(12, 1)], &string_mhod(1, "Road Trip"));
        let lists = rec(b"mhlp", 92, &[(8, 2)], &[master, other].concat());
        let playlists = rec(b"mhsd", 96, &[(12, 2)], &lists);
        rec(b"mhbd", 244, &[(20, 2)], &[tracks, playlists].concat())
    }

    fn db(name: &str) -> Vec<u8> {
        // the master's title after another of its mhods, as Finder writes them
        db_with(1, &[string_mhod(100, ""), string_mhod(1, name)])
    }

    fn name(bytes: &[u8]) -> Option<String> {
        name_from(&mut Cursor::new(bytes), bytes.len() as u64)
    }

    #[test]
    fn the_master_playlists_title() {
        assert_eq!(name(&db("Sergei’s iPod")).as_deref(), Some("Sergei’s iPod"));
        assert_eq!(name(&db("iPod de María 🎧")).as_deref(), Some("iPod de María 🎧"));
        assert_eq!(name(&db("آيبود سارة")).as_deref(), Some("آيبود سارة"));
        // spaces and line breaks gathered into single spaces
        assert_eq!(name(&db("  Two\nlines\t ")).as_deref(), Some("Two lines"));
    }

    #[test]
    fn no_name_without_a_hidden_master_or_a_title() {
        assert_eq!(name(&db_with(0, &[string_mhod(1, "Sergei’s iPod")])), None, "the first isn't hidden");
        assert_eq!(name(&db_with(1, &[string_mhod(100, "x")])), None, "no title");
        assert_eq!(name(&db("")), None);
        assert_eq!(name(&db(" \n ")), None);
        assert_eq!(name(b""), None);
        assert_eq!(name(b"mhbd"), None);
        // the iTunesCDB's or another file's header
        let mut other = db("Sergei’s iPod");
        other[..4].copy_from_slice(b"mhbx");
        assert_eq!(name(&other), None);
    }

    #[test]
    fn a_long_name_is_cut_on_a_whole_character() {
        let long = "😀".repeat(200); // 400 units
        let got = name(&db(&long)).unwrap();
        assert_eq!(got.chars().count(), (MAX_NAME_BYTES / 4) as usize);
        let odd = format!("{}a😀", "b".repeat(253)); // the pair straddles the cut
        assert_eq!(name(&db(&odd)).unwrap(), format!("{}a", "b".repeat(253)));
    }

    #[test]
    fn broken_strings_have_no_name() {
        // a lone half of a pair, not at the cut
        let mut d = db("ab");
        let pos = d.windows(4).rposition(|w| w == [b'a', 0, b'b', 0]).unwrap();
        d[pos..pos + 2].copy_from_slice(&0xd800u16.to_le_bytes());
        assert_eq!(name(&d), None);
    }

    /// Every record of a good file, one at a time, given a damaged length:
    /// no panic, no endless walk, and a name only if the walk still holds
    #[test]
    fn damaged_lengths_and_counts() {
        let good = db("Sergei’s iPod");
        let mut at = 0;
        let mut starts = Vec::new();
        while at + 4 <= good.len() {
            if good[at..at + 2] == *b"mh" {
                starts.push(at);
            }
            at += 1;
        }
        assert!(starts.len() >= 9, "{starts:?}");
        for &s in &starts {
            for off in [4usize, 8, 12, 20] {
                for bad in [0u32, 1, 3, 39, 0x7fff_ffff, 0xffff_ffff] {
                    let mut d = good.clone();
                    if s + off + 4 > d.len() {
                        continue;
                    }
                    d[s + off..s + off + 4].copy_from_slice(&bad.to_le_bytes());
                    // no panic and a quick answer; a name, when given, is the real one
                    if let Some(n) = name(&d) {
                        assert_eq!(n, "Sergei’s iPod", "record at {s}, field {off} = {bad}");
                    }
                }
            }
        }
        // cut short anywhere
        for cut in 0..good.len() {
            assert_eq!(name(&good[..cut]), None, "cut at {cut}");
        }
    }

    #[test]
    fn a_record_leading_back_is_not_followed() {
        // the tracks' section claims to be one byte long: its header can't fit
        let mut d = db("Sergei’s iPod");
        d[244 + 8..244 + 12].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(name(&d), None);
        // the mhbd claims more than the file
        let mut d = db("Sergei’s iPod");
        let n = d.len() as u32 + 1;
        d[8..12].copy_from_slice(&n.to_le_bytes());
        assert_eq!(name(&d), None);
        // a huge section count ends with the sections there are
        let mut d = db("Sergei’s iPod");
        d[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(name(&d).as_deref(), Some("Sergei’s iPod"));
        // a huge mhod count likewise
        let mut d = db_with(1, &[string_mhod(100, "")]);
        let master = d.windows(4).position(|w| w == b"mhyp").unwrap();
        d[master + 12..master + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(name(&d), None);
    }

    #[test]
    fn reads_the_volume() {
        let root = std::env::temp_dir().join(format!("rw-core-itunesdb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("iPod_Control/iTunes")).unwrap();
        assert_eq!(read_name(&root), None, "missing");
        let file = root.join(ITUNESDB);
        std::fs::write(&file, db("Sergei’s iPod")).unwrap();
        assert_eq!(read_name(&root).as_deref(), Some("Sergei’s iPod"));
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(read_name(&root), None, "a folder");
        std::fs::remove_dir(&file).unwrap();
        #[cfg(unix)]
        {
            let real = root.join("real");
            std::fs::write(&real, db("Sergei’s iPod")).unwrap();
            std::os::unix::fs::symlink(&real, &file).unwrap();
            assert_eq!(read_name(&root), None, "a link");
            std::fs::remove_file(&file).unwrap();
            let c = std::ffi::CString::new(file.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: a NUL-terminated path
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            assert_eq!(read_name(&root), None, "a FIFO");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
