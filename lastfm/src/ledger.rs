//! The ledger: which log lines have gone to Last.fm, so that nothing is sent
//! twice when the log couldn't be emptied (the iPod was pulled out, the
//! program stopped).
//!
//! One JSON record per line, appended and flushed to disk (`sync_all`) before
//! the next step:
//! - `inflight` before a batch is sent;
//! - `done` with the outcome once Last.fm has answered;
//! - `unsent` when the request certainly never reached Last.fm.
//!
//! The last record of a key wins. A key is the SHA-256 of the Last.fm account
//! name and the line's bytes: the same line from any iPod, under any volume
//! name or drive letter, is the same play for that account, and another
//! account starts afresh. Records of plays older than [`KEEP_SECS`] are dropped
//! when the ledger is rewritten: Last.fm refuses those plays anyway.
//!
//! The ledger is only this computer's memory. Before anything is sent, the
//! account's own history is checked too (see `send`).
//!
//! Records written before 2026-11-15 r2 have no `"v"` and were keyed by a
//! device id and the line. They are kept apart and still honoured for the
//! device id they were made with ([`Key::legacy`]), until they age out.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "ledger.jsonl";
/// Far longer than Last.fm's 14 days
pub const KEEP_SECS: i64 = 60 * 86_400;

/// The iPod: its USB serial number (FireWire GUID) or another name for it.
/// It names the archive folder and finds old ledger records; it isn't part
/// of the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub [u8; 32]);

impl Key {
    /// A line sent to an account
    pub fn of(account: &str, line: &[u8]) -> Key {
        Key::hash(b"rw-lastfm 2\0", account.as_bytes(), line)
    }

    /// The key of the first version: device id and line
    pub fn legacy(device: &DeviceId, line: &[u8]) -> Key {
        Key::hash(b"rw-lastfm 1\0", device.0.as_bytes(), line)
    }

    fn hash(tag: &[u8], who: &[u8], line: &[u8]) -> Key {
        let mut h = Sha256::new();
        h.update(tag);
        h.update(who);
        h.update(b"\0");
        h.update(line);
        Key(h.finalize().into())
    }

    pub fn hex(&self) -> String {
        crate::api::hex(&self.0)
    }

    fn from_hex(s: &str) -> Option<Key> {
        if s.len() != 64 {
            return None;
        }
        let mut k = [0u8; 32];
        for (i, b) in k.iter_mut().enumerate() {
            *b = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
        }
        Some(Key(k))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Sent or about to be; Last.fm's answer wasn't recorded
    Inflight { since: i64 },
    /// Settled: `accepted`, `ignored:<code>`, `refused:6`, `found` (already in
    /// the account's history) or `unverified` (unanswered, not in a history
    /// that could be read, and now too old to send again)
    Done { outcome: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub state: State,
    /// The play's start, UTC
    pub play: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    /// 2 for account keys; absent in records of the first version
    #[serde(default, skip_serializing_if = "Option::is_none")]
    v: Option<u8>,
    k: String,
    s: String,
    /// The play's start, UTC
    ts: i64,
    /// When the record was written
    at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    r: Option<String>,
}

/// A change to write
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Inflight,
    Done(String),
    Unsent,
}

pub struct Ledger {
    path: PathBuf,
    entries: HashMap<Key, Entry>,
    /// Records of the first version, by their device keys
    legacy: HashMap<Key, Entry>,
    /// Records of a later version of this program, kept as they are
    newer: Vec<Vec<u8>>,
    /// Records in the file, to know when rewriting it is worth it
    records: usize,
    /// Lines that couldn't be read (a record cut by a crash)
    pub damaged: usize,
}

impl Ledger {
    /// Reads the ledger in `dir`; a missing file is an empty ledger
    pub fn open(dir: &Path) -> io::Result<Ledger> {
        let path = dir.join(FILE_NAME);
        let mut l = Ledger {
            path,
            entries: HashMap::new(),
            legacy: HashMap::new(),
            newer: Vec::new(),
            records: 0,
            damaged: 0,
        };
        let f = match File::open(&l.path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(l),
            Err(e) => return Err(e),
        };
        for line in BufReader::new(f).split(b'\n') {
            let line = line?;
            if line.is_empty() {
                continue;
            }
            l.records += 1;
            if newer_version(&line) {
                l.newer.push(line);
                continue;
            }
            match serde_json::from_slice::<Record>(&line).ok().and_then(|r| Some((Key::from_hex(&r.k)?, r)))
            {
                Some((key, r)) => l.apply(key, &r),
                None => l.damaged += 1,
            }
        }
        Ok(l)
    }

    fn apply(&mut self, key: Key, r: &Record) {
        let map = match r.v {
            Some(2) => &mut self.entries,
            None => &mut self.legacy,
            Some(_) => {
                self.damaged += 1;
                return;
            }
        };
        let state = match r.s.as_str() {
            "inflight" => State::Inflight { since: r.at },
            "done" => State::Done { outcome: r.r.clone().unwrap_or_default() },
            "unsent" => {
                map.remove(&key);
                return;
            }
            _ => {
                self.damaged += 1;
                return;
            }
        };
        map.insert(key, Entry { state, play: r.ts });
    }

    /// The state of a line for an account; a first-version record made with
    /// `device` counts when there is no current one
    pub fn get(&self, key: &Key) -> Option<&Entry> {
        self.entries.get(key)
    }

    pub fn get_or_legacy(&self, key: &Key, legacy: &Key) -> Option<&Entry> {
        self.entries.get(key).or_else(|| self.legacy.get(legacy))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Appends the changes and flushes them to disk before returning. Only
    /// then does the ledger in memory change. `now` stamps the records: an
    /// `inflight` one's time is when its batch went out.
    pub fn record(&mut self, changes: &[(Key, i64, Change)], now: i64) -> io::Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let records: Vec<(Key, Record)> = changes
            .iter()
            .map(|(k, play, c)| {
                let (s, r) = match c {
                    Change::Inflight => ("inflight", None),
                    Change::Done(o) => ("done", Some(o.clone())),
                    Change::Unsent => ("unsent", None),
                };
                (*k, Record { v: Some(2), k: k.hex(), s: s.into(), ts: *play, at: now, r })
            })
            .collect();
        let mut buf = Vec::new();
        for (_, r) in &records {
            serde_json::to_writer(&mut buf, r).map_err(io::Error::other)?;
            buf.push(b'\n');
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut f = OpenOptions::new().create(true).append(true).open(&self.path)?;
        // A record cut by a crash leaves no line break: start on a new line
        if f.metadata()?.len() > 0 && !ends_with_newline(&self.path)? {
            f.write_all(b"\n")?;
        }
        f.write_all(&buf)?;
        crate::fsutil::sync_file(&f)?;
        self.records += records.len();
        for (k, r) in &records {
            self.apply(*k, r);
        }
        Ok(())
    }

    /// Rewrites the file with one record per key, without the old plays,
    /// when that saves enough. Atomic: a new file, flushed, then renamed.
    pub fn compact(&mut self, now: i64) -> io::Result<bool> {
        let before = self.entries.len() + self.legacy.len();
        self.entries.retain(|_, e| e.play >= now - KEEP_SECS);
        self.legacy.retain(|_, e| e.play >= now - KEEP_SECS);
        let live = self.entries.len() + self.legacy.len() + self.newer.len();
        let dropped = before + self.newer.len() - live;
        if dropped == 0 && self.records <= live * 2 + 200 && self.damaged == 0 {
            return Ok(false);
        }
        let mut buf = Vec::new();
        for (v, map) in [(Some(2), &self.entries), (None, &self.legacy)] {
            let mut keys: Vec<&Key> = map.keys().collect();
            keys.sort();
            for k in keys {
                let e = &map[k];
                let (s, r, at) = match &e.state {
                    State::Inflight { since } => ("inflight", None, *since),
                    State::Done { outcome } => ("done", Some(outcome.clone()), now),
                };
                let rec = Record { v, k: k.hex(), s: s.into(), ts: e.play, at, r };
                serde_json::to_writer(&mut buf, &rec).map_err(io::Error::other)?;
                buf.push(b'\n');
            }
        }
        for line in &self.newer {
            buf.extend_from_slice(line);
            buf.push(b'\n');
        }
        crate::fsutil::replace_file(&self.path, &buf)?;
        self.records = live;
        self.damaged = 0;
        Ok(true)
    }
}

/// A record with `"v"` above 2: written by a later version of this program
fn newer_version(line: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(line)
        .ok()
        .and_then(|v| v.get("v")?.as_u64())
        .is_some_and(|v| v > 2)
}

fn ends_with_newline(path: &Path) -> io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = File::open(path)?;
    if f.metadata()?.len() == 0 {
        return Ok(true);
    }
    f.seek(SeekFrom::End(-1))?;
    let mut b = [0u8; 1];
    f.read_exact(&mut b)?;
    Ok(b[0] == b'\n')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::tests::scratch;

    const ACC: &str = "mockuser";

    fn dev() -> DeviceId {
        DeviceId("000A27001234ABCD".into())
    }

    #[test]
    fn keys_depend_on_line_and_account() {
        let a = Key::of(ACC, b"A\tB\tC\t1\t100\tL\t1794741049\t");
        assert_eq!(a, Key::of(ACC, b"A\tB\tC\t1\t100\tL\t1794741049\t"));
        assert_ne!(a, Key::of(ACC, b"A\tB\tC\t1\t100\tL\t1794741050\t"));
        assert_ne!(a, Key::of("someone-else", b"A\tB\tC\t1\t100\tL\t1794741049\t"));
        // Not the first version's key for the same line
        assert_ne!(a, Key::legacy(&dev(), b"A\tB\tC\t1\t100\tL\t1794741049\t"));
        assert_eq!(Key::from_hex(&a.hex()), Some(a));
    }

    #[test]
    fn records_survive_reopening_and_the_last_one_wins() {
        let dir = scratch("ledger-reopen");
        let k1 = Key::of(ACC, b"one");
        let k2 = Key::of(ACC, b"two");
        let k3 = Key::of(ACC, b"three");
        let mut l = Ledger::open(&dir).unwrap();
        assert!(l.is_empty());
        l.record(&[(k1, 100, Change::Inflight), (k2, 200, Change::Inflight), (k3, 300, Change::Inflight)], 1000)
            .unwrap();
        l.record(&[(k1, 100, Change::Done("accepted".into())), (k2, 200, Change::Unsent)], 1001).unwrap();

        let l = Ledger::open(&dir).unwrap();
        assert_eq!(l.get(&k1).unwrap().state, State::Done { outcome: "accepted".into() });
        assert_eq!(l.get(&k2), None);
        assert_eq!(l.get(&k3).unwrap().state, State::Inflight { since: 1000 });
        assert_eq!(l.get(&k3).unwrap().play, 300);
        assert_eq!(l.damaged, 0);
    }

    #[test]
    fn a_record_cut_by_a_crash_is_skipped_and_the_next_starts_cleanly() {
        let dir = scratch("ledger-cut");
        let k1 = Key::of(ACC, b"one");
        let k2 = Key::of(ACC, b"two");
        let mut l = Ledger::open(&dir).unwrap();
        l.record(&[(k1, 100, Change::Done("accepted".into()))], 1000).unwrap();
        // A crash in the middle of the next append
        let mut f = OpenOptions::new().append(true).open(dir.join(FILE_NAME)).unwrap();
        f.write_all(br#"{"k":"abc","s":"inf"#).unwrap();
        drop(f);
        let mut l = Ledger::open(&dir).unwrap();
        assert_eq!(l.damaged, 1);
        assert!(l.get(&k1).is_some());
        l.record(&[(k2, 200, Change::Done("ignored:1".into()))], 1001).unwrap();
        let l = Ledger::open(&dir).unwrap();
        assert_eq!(l.damaged, 1);
        assert_eq!(l.get(&k2).unwrap().state, State::Done { outcome: "ignored:1".into() });
    }

    #[test]
    fn compaction_keeps_current_state_and_drops_old_plays() {
        let dir = scratch("ledger-compact");
        let now = 10_000_000;
        let old = Key::of(ACC, b"old");
        let fresh = Key::of(ACC, b"fresh");
        let pending = Key::of(ACC, b"pending");
        let mut l = Ledger::open(&dir).unwrap();
        l.record(&[(old, now - KEEP_SECS - 1, Change::Done("accepted".into()))], now).unwrap();
        for _ in 0..3 {
            l.record(&[(fresh, now - 100, Change::Inflight)], now).unwrap();
            l.record(&[(fresh, now - 100, Change::Done("accepted".into()))], now).unwrap();
        }
        l.record(&[(pending, now - 50, Change::Inflight)], now - 5).unwrap();
        assert!(l.compact(now).unwrap());
        let text = fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert_eq!(text.lines().count(), 2);
        let l = Ledger::open(&dir).unwrap();
        assert_eq!(l.get(&old), None);
        assert_eq!(l.get(&fresh).unwrap().state, State::Done { outcome: "accepted".into() });
        assert_eq!(l.get(&pending).unwrap().state, State::Inflight { since: now - 5 });
        // Nothing to gain the second time
        let mut l = l;
        assert!(!l.compact(now).unwrap());
    }

    /// Review 1, H2: records of the first version (device keys, no "v") are
    /// still honoured for their device, survive tidying, and never collide
    /// with account keys
    #[test]
    fn first_version_records_are_still_honoured() {
        let dir = scratch("ledger-legacy");
        let line = b"A\tB\tC\t1\t100\tL\t1794741049\t";
        let old = Key::legacy(&dev(), line);
        let rec = format!(r#"{{"k":"{}","s":"done","ts":1794741049,"at":1794741100,"r":"accepted"}}"#, old.hex());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), format!("{rec}\n")).unwrap();
        let mut l = Ledger::open(&dir).unwrap();
        let new = Key::of(ACC, line);
        assert_eq!(l.get(&new), None);
        assert_eq!(l.get_or_legacy(&new, &old).unwrap().state, State::Done { outcome: "accepted".into() });
        // Another device's old key doesn't match
        assert_eq!(l.get_or_legacy(&new, &Key::legacy(&DeviceId("volume:IPOD 1".into()), line)), None);
        // A current record wins over the old one
        l.record(&[(new, 1794741049, Change::Inflight)], 1794741200).unwrap();
        assert_eq!(l.get_or_legacy(&new, &old).unwrap().state, State::Inflight { since: 1794741200 });
        // Tidying keeps both kinds apart
        l.damaged = 1;
        assert!(l.compact(1794741300).unwrap());
        let l = Ledger::open(&dir).unwrap();
        assert_eq!(l.get(&old), None, "the old record isn't read as a current one");
        assert!(l.get_or_legacy(&Key::of(ACC, b"other"), &old).is_some());
        assert_eq!(l.get(&new).unwrap().state, State::Inflight { since: 1794741200 });
    }

    /// Review 2, N6: records of a later version survive tidying unchanged
    #[test]
    fn newer_records_are_kept_as_they_are() {
        let dir = scratch("ledger-newer");
        let newer = r#"{"v":3,"k":"whatever-a-later-version-writes","state":{"x":1}}"#;
        let mut l = Ledger::open(&dir).unwrap();
        let k = Key::of(ACC, b"one");
        l.record(&[(k, 1794741049, Change::Done("accepted".into()))], 1794741100).unwrap();
        let mut f = OpenOptions::new().append(true).open(dir.join(FILE_NAME)).unwrap();
        f.write_all(format!("{newer}\nnot json\n").as_bytes()).unwrap();
        drop(f);
        let mut l = Ledger::open(&dir).unwrap();
        assert_eq!(l.damaged, 1, "only the broken line");
        assert!(l.compact(1794741200).unwrap());
        let text = fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert!(text.lines().any(|line| line == newer), "{text}");
        assert!(!text.contains("not json"));
        let l = Ledger::open(&dir).unwrap();
        assert_eq!(l.get(&k).unwrap().state, State::Done { outcome: "accepted".into() });
        assert_eq!((l.damaged, l.newer.len()), (0, 1));
    }
}
