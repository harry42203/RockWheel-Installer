//! The writer's rules, its backup, and faults: a cut at every write, short
//! writes, a read-back that doesn't match, a disk swapped between the check
//! and the write. All on disks in memory.

use super::testimg::{bootloader, build, ipod_file, Layout};
use super::*;
use crate::testvol::scratch;

/// The owner's Video without a bootloader: Apple's firmware ends 1000 bytes
/// before 0x736000, so entryOffset becomes 0x736000 as on his iPod
fn stock_owner(seed: u64) -> (Layout, Vec<u8>) {
    let l = Layout::owner(0x736000 - 1000, 0);
    let img = build(&l, None, seed);
    (l, img)
}

fn ours() -> BootFile {
    parse_ipod_file(&ipod_file(&bootloader(51_988, 1))).unwrap()
}

/// The test bootloaders aren't in the app's table: the checks of a kept
/// plan take this one instead (one test keeps the real table)
fn known(sha: &str) -> bool {
    sha == ours().payload_sha256
}

/// A disk with faults, counting what is written
struct Faulty {
    d: MemDisk,
    written: u64,
    /// After this many bytes the cable is out: that write keeps its prefix,
    /// and every call after it fails until `cut` is cleared
    cut_after: Option<u64>,
    cut: bool,
    short: Option<usize>,
    /// A read of this offset gets a flipped byte, after this many reads of
    /// it went through (the write reads each region once before writing)
    garble_read_at: Option<(u64, usize)>,
    /// The next write at this offset gets a flipped byte
    garble_write_at: Option<u64>,
    writes: usize,
}

impl Faulty {
    fn new(img: Vec<u8>) -> Faulty {
        Faulty { d: MemDisk(img), written: 0, cut_after: None, cut: false, short: None, garble_read_at: None, garble_write_at: None, writes: 0 }
    }
}

fn gone() -> io::Error {
    io::Error::other("the iPod went away")
}

impl SectorRead for Faulty {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if self.cut {
            return Err(gone());
        }
        self.d.read_at(offset, buf)?;
        if let Some((at, skip)) = self.garble_read_at {
            if at == offset {
                if skip == 0 {
                    self.garble_read_at = None;
                    buf[0] ^= 0xff;
                } else {
                    self.garble_read_at = Some((at, skip - 1));
                }
            }
        }
        Ok(())
    }
}

impl SectorWrite for Faulty {
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<usize> {
        if self.cut {
            return Err(gone());
        }
        self.writes += 1;
        let mut n = buf.len().min(self.short.unwrap_or(usize::MAX));
        if let Some(limit) = self.cut_after {
            if self.written + n as u64 >= limit {
                n = (limit - self.written) as usize;
                self.d.write_at(offset, &buf[..n])?;
                self.written += n as u64;
                self.cut = true;
                return Err(gone());
            }
        }
        if self.garble_write_at == Some(offset) {
            self.garble_write_at = None;
            let mut copy = buf[..n].to_vec();
            copy[0] ^= 0xff;
            self.d.write_at(offset, &copy)?;
        } else {
            self.d.write_at(offset, &buf[..n])?;
        }
        self.written += n as u64;
        Ok(n)
    }
    fn sync(&mut self) -> io::Result<()> {
        if self.cut {
            Err(gone())
        } else {
            Ok(())
        }
    }
}

fn kept(p: &Plan, name: &str) -> (Kept, PathBuf) {
    let dir = scratch(&format!("bootwrite-{name}"));
    let k = keep(p, &dir.join("backup")).unwrap();
    (k, dir)
}

#[test]
fn ipod_files() {
    let good = ipod_file(&[1, 2, 3]);
    let f = parse_ipod_file(&good).unwrap();
    assert_eq!(f.payload, vec![1, 2, 3]);
    let mut wrong_model = good.clone();
    wrong_model[4..8].copy_from_slice(b"ipco");
    assert!(matches!(parse_ipod_file(&wrong_model), Err(BootError::BadFile(_))));
    let mut wrong_sum = good.clone();
    wrong_sum[3] ^= 1;
    assert!(matches!(parse_ipod_file(&wrong_sum), Err(BootError::BadFile(_))));
    assert!(parse_ipod_file(&good[..8]).is_err());
    // not in the table
    assert_eq!(known_file(&good), Err(BootError::UnknownFile));
}

#[test]
fn a_first_install_writes_two_regions_only() {
    let (l, img) = stock_owner(1);
    let mut d = MemDisk(img.clone());
    let p = plan(&mut d, 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    assert_eq!(p.entry_offset, 0x736000);
    assert_eq!(p.length, 51_988);
    assert_eq!(p.padded, 53_248);
    assert_eq!(p.existing, Existing::None);
    assert_eq!(p.regions[0].offset as usize, l.osos_data() + 0x736000);
    assert_eq!(p.regions[1].offset as usize, l.fw_start() + 0x4000);
    let (k, dir) = kept(&p, "first");
    write(&mut d, &p, None, &k).unwrap();
    // only those bytes changed
    let changed: Vec<usize> = (0..img.len()).filter(|&i| img[i] != d.0[i]).collect();
    let in_region = |i: usize| p.regions.iter().any(|r| (r.offset as usize..r.offset as usize + r.new.len()).contains(&i));
    assert!(changed.iter().all(|&i| in_region(i)));
    // as the window reads it
    let info = crate::diskinfo::read(&mut d, 2048, None).unwrap();
    assert_eq!(crate::diskinfo::readiness(&info), crate::diskinfo::Readiness::Ready);
    assert_eq!(state(&mut d, &p).unwrap(), State::New);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn policies_and_refusals() {
    // a bootloader is there: a first install refuses, whatever it is
    let l = Layout::owner(0x736000 + 49_000, 0x736000);
    let img = build(&l, Some(&bootloader(49_000, 7)), 2);
    let mut d = MemDisk(img);
    let e = plan(&mut d, 2048, None, &ours(), Policy::FirstInstallOnly).unwrap_err();
    assert_eq!(e, BootError::AlreadyInstalled { known: None });
    assert!(matches!(plan(&mut d, 2048, None, &ours(), Policy::AllowKnown), Err(BootError::AlreadyInstalled { .. })));
    assert!(plan(&mut d, 2048, None, &ours(), Policy::AllowAny).is_ok());

    // too big to fit before RSRC: ipodpatcher would move the images
    let (_, img) = stock_owner(3);
    let big = parse_ipod_file(&ipod_file(&bootloader(60_000, 2))).unwrap();
    let e = plan(&mut MemDisk(img), 2048, None, &big, Policy::FirstInstallOnly).unwrap_err();
    assert!(matches!(e, BootError::NoRoom { .. }), "{e}");

    // the largest that fits: 0x748000 - 0x4800 - 0x736000 = 55,296
    let (_, img) = stock_owner(4);
    let edge = parse_ipod_file(&ipod_file(&bootloader(55_296, 3))).unwrap();
    assert!(plan(&mut MemDisk(img.clone()), 2048, None, &edge, Policy::FirstInstallOnly).is_ok());
    let over = parse_ipod_file(&ipod_file(&bootloader(55_297, 3))).unwrap();
    assert!(matches!(plan(&mut MemDisk(img), 2048, None, &over, Policy::FirstInstallOnly), Err(BootError::NoRoom { .. })));

    // OSOS not first, another model
    let mut l = Layout::owner(0x736000 - 1000, 0);
    l.images.swap(0, 1);
    let img = build(&l, None, 5);
    assert!(matches!(plan(&mut MemDisk(img), 2048, None, &ours(), Policy::FirstInstallOnly), Err(BootError::Unusual(_))));
    let mut l = Layout::owner(0x736000 - 1000, 0);
    l.images[0].vers = 0x62 << 8;
    let img = build(&l, None, 6);
    assert_eq!(plan(&mut MemDisk(img), 2048, None, &ours(), Policy::FirstInstallOnly), Err(BootError::NotVideo));
}

#[test]
fn the_backup_round_trips_and_is_kept_before_writing() {
    let (_, img) = stock_owner(8);
    let mut d = MemDisk(img);
    let p = plan(&mut d, 2048, Some(1 << 30), &ours(), Policy::FirstInstallOnly).unwrap();
    let (k, dir) = kept(&p, "backup");
    let back = dir.join("backup");
    assert_eq!(k.dir(), back);
    assert_eq!(load(&back).unwrap(), p);
    assert_eq!(status(&back).as_deref(), Some("writing"));
    assert_eq!(pending(&dir), vec![back.clone()]);
    // the ~55 KB that change, old and new, as hex
    let file = back.join("backup.json");
    let size = std::fs::metadata(&file).unwrap().len();
    assert!(size < 400_000, "{size}");
    // a crash before the status file: still pending (L4)
    std::fs::remove_file(back.join("status")).unwrap();
    assert_eq!(pending(&dir), vec![back.clone()]);
    // tampered: refused, and a write with it refuses before writing (L7)
    let mut json = std::fs::read(&file).unwrap();
    let i = json.len() / 2;
    json[i] = if json[i] == b'0' { b'1' } else { b'0' };
    std::fs::write(&file, &json).unwrap();
    assert!(load(&back).is_err());
    let mut d = MemDisk(build(&Layout::owner(0x736000 - 1000, 0), None, 8));
    let before = d.0.clone();
    assert!(matches!(write(&mut d, &p, Some(1 << 30), &k), Err(WriteError::Backup(_))));
    assert!(d.0 == before);
    set_status(&back, "restored").unwrap();
    assert!(pending(&dir).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

/// The reviewer's probe (H1): a link planted under any name keep() writes
/// is never followed and nothing is truncated. Since round 2 (N2) a leftover
/// at the temporary name is unlinked first, which removes the link itself:
/// the backup is kept as plain files and the link's target is untouched.
#[cfg(unix)]
#[test]
fn keep_never_follows_a_planted_link() {
    let (_, img) = stock_owner(15);
    let p = plan(&mut MemDisk(img), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    for name in ["backup.json.tmp", "backup.json.sha256.tmp", "status.tmp"] {
        let base = scratch(&format!("bootwrite-link-{name}"));
        let run = base.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let victim = base.join("victim.txt");
        std::fs::write(&victim, b"precious").unwrap();
        std::os::unix::fs::symlink(&victim, run.join(name)).unwrap();
        keep(&p, &run).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious", "{name}");
        for f in ["backup.json", "backup.json.sha256", "status"] {
            assert!(std::fs::symlink_metadata(run.join(f)).unwrap().file_type().is_file(), "{name} {f}");
        }
        assert_eq!(load(&run).unwrap(), p);
        // a hard link too
        let hard = base.join("hard");
        std::fs::create_dir_all(&hard).unwrap();
        std::fs::hard_link(&victim, hard.join(name)).unwrap();
        keep(&p, &hard).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious", "{name}");
        std::fs::remove_dir_all(&base).unwrap();
    }
}

/// A disk whose flush is always refused
struct NoSync(MemDisk);

impl SectorRead for NoSync {
    fn read_at(&mut self, o: u64, b: &mut [u8]) -> io::Result<()> {
        self.0.read_at(o, b)
    }
}

impl SectorWrite for NoSync {
    fn write_at(&mut self, o: u64, b: &[u8]) -> io::Result<usize> {
        self.0.write_at(o, b)
    }
    fn sync(&mut self) -> io::Result<()> {
        Err(io::Error::other("the flush was refused"))
    }
}

/// The reviewer's probe (M2): a failing flush rolls back, and the putting
/// back decides by reading back, so the result is "put back", not "left
/// half prepared", on a disk that is the original byte for byte
#[test]
fn a_failing_sync_rolls_back_to_the_original() {
    let (_, img) = stock_owner(16);
    let p = plan(&mut MemDisk(img.clone()), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    let (k, dir) = kept(&p, "nosync");
    let mut d = NoSync(MemDisk(img.clone()));
    let e = write(&mut d, &p, None, &k).unwrap_err();
    assert!(matches!(e, WriteError::RolledBack(_)), "{e}");
    assert!(d.0 .0 == img, "not the original");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Every place the cable can come out during the write. After the cut the
/// disk is reconnected and the kept backup applied (as the next run does):
/// - a replace ends as the original or the new disk, byte for byte;
/// - a first install the same, except where it was cut before its directory
///   sector changed: that is settled without writing, the directory and
///   everything outside the bootloader's sectors being the original's.
#[test]
fn a_cut_at_every_write() {
    let older = bootloader(49_000, 77);
    let replace = build(&Layout::owner(0x736000 + 49_000, 0x736000), Some(&older), 90);
    for (name, img, policy) in [("first install", stock_owner(9).1, Policy::FirstInstallOnly), ("replace", replace, Policy::AllowAny)] {
        cuts(name, img, policy);
    }
}

fn cuts(name: &str, img: Vec<u8>, policy: Policy) {
    let mut clean = MemDisk(img.clone());
    let p = plan(&mut clean, 2048, None, &ours(), policy).unwrap();
    let (k, dir) = kept(&p, &format!("cuts-{}", name.replace(' ', "-")));
    write(&mut clean, &p, None, &k).unwrap();
    let new_img = clean.0.clone();
    let boot = p.regions[0].new.len() as u64;
    let dirs = p.regions[1].new.len() as u64;
    let (b0, b1) = (p.regions[0].offset as usize, p.regions[0].offset as usize + boot as usize);
    // ...and inside entry 0's changed bytes (528..552 of the directory
    // sector): a torn directory sector
    let points = [0, 1, boot / 2, boot - 1, boot, boot + 1, boot + 530, boot + 545, boot + dirs / 2, boot + dirs - 1, boot + dirs];
    let mut table = Vec::new();
    for &at in &points {
        let mut d = Faulty::new(img.clone());
        d.cut_after = Some(at);
        let res = write(&mut d, &p, None, &k);
        d.cut = false;
        d.cut_after = None;
        let after_cut = state(&mut d, &p).unwrap();
        let dir_at = p.regions[1].offset as usize;
        let dir_old = d.d.0[dir_at..dir_at + 2048] == p.regions[1].old[..];
        // reconnected: the backup from the computer
        let plan_back = load(&dir.join("backup")).unwrap();
        let r = restore_with(&mut d, &plan_back, None, &known).unwrap();
        let outside_same = d.d.0[..b0] == img[..b0] && d.d.0[b1..] == img[b1..];
        let fin = if d.d.0 == img {
            "original"
        } else if d.d.0 == new_img {
            "new"
        } else if r == Restored::Settled && outside_same {
            "original but for the unused bootloader sectors"
        } else {
            "NEITHER"
        };
        table.push(format!(
            "{name}: cut after {at:>6} bytes: write {:?}; then {after_cut:?}; restore {r:?}; result {fin}",
            res.err().map(|e| e.to_string().chars().take(40).collect::<String>())
        ));
        assert_ne!(fin, "NEITHER", "{}", table.last().unwrap());
        match (after_cut, policy) {
            (State::Mixed, Policy::FirstInstallOnly) if dir_old => assert_eq!(r, Restored::Settled),
            (State::Mixed, _) => assert_eq!(r, Restored::PutBack),
            (State::Original, _) => assert_eq!(fin, "original"),
            (State::New, _) => assert_eq!(fin, "new"),
            (State::Foreign, _) => panic!("a cut can't leave a foreign sector"),
        }
    }
    eprintln!("{}", table.join("\n"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A cut while putting back after a mismatch, the directory going back
/// first: 100 bytes into the old directory sector (its first 528 bytes are
/// the same old and new) leaves it new; 100 bytes into the old bootloader
/// sectors leaves the directory old, which settles a first install and puts
/// a replace back
#[test]
fn a_cut_during_the_putting_back() {
    let older = bootloader(49_000, 78);
    let replace = build(&Layout::owner(0x736000 + 49_000, 0x736000), Some(&older), 91);
    for (img, policy) in [(stock_owner(10).1, Policy::FirstInstallOnly), (replace, Policy::AllowAny)] {
        let p = plan(&mut MemDisk(img.clone()), 2048, None, &ours(), policy).unwrap();
        let (k, dir) = kept(&p, &format!("cutback-{policy:?}"));
        let total = p.regions[0].new.len() as u64 + p.regions[1].new.len() as u64;
        let second = if policy == Policy::FirstInstallOnly { Restored::Settled } else { Restored::PutBack };
        for (cut, then, restored) in [(total + 100, State::New, Restored::WasNew), (total + 2048 + 100, State::Mixed, second)] {
            let mut d = Faulty::new(img.clone());
            // the directory reads back wrong, then the cable comes out during the undo
            d.garble_read_at = Some((p.regions[1].offset, 1));
            d.cut_after = Some(cut);
            let e = write(&mut d, &p, None, &k).unwrap_err();
            assert!(matches!(e, WriteError::RestoreFailed { .. }), "{e}");
            d.cut = false;
            d.cut_after = None;
            assert_eq!(state(&mut d, &p).unwrap(), then);
            assert_eq!(restore_with(&mut d, &load(&dir.join("backup")).unwrap(), None, &known).unwrap(), restored);
            if restored == Restored::PutBack {
                assert!(d.d.0 == img, "not the original");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn short_writes_give_the_same_disk() {
    let (_, img) = stock_owner(11);
    let mut clean = MemDisk(img.clone());
    let p = plan(&mut clean, 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    let (k, dir) = kept(&p, "short");
    write(&mut clean, &p, None, &k).unwrap();
    let mut d = Faulty::new(img);
    d.short = Some(2048);
    write(&mut d, &p, None, &k).unwrap();
    assert!(d.writes > 2);
    assert!(d.d.0 == clean.0, "short writes gave another disk");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_mismatch_puts_the_old_bytes_back() {
    let (_, img) = stock_owner(12);
    let p = plan(&mut MemDisk(img.clone()), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    let (k, dir) = kept(&p, "mismatch");
    for (what, region) in [("read", 0), ("read", 1), ("write", 0), ("write", 1)] {
        let mut d = Faulty::new(img.clone());
        if what == "read" {
            d.garble_read_at = Some((p.regions[region].offset, 1));
        } else {
            d.garble_write_at = Some(p.regions[region].offset);
        }
        let e = write(&mut d, &p, None, &k).unwrap_err();
        assert!(matches!(e, WriteError::RolledBack(_)), "{what} {region}: {e}");
        assert!(d.d.0 == img, "{what} {region}: not the original");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn another_disk_between_the_check_and_the_write() {
    let (l, img) = stock_owner(13);
    let p = plan(&mut MemDisk(img.clone()), 2048, Some(img.len() as u64), &ours(), Policy::FirstInstallOnly).unwrap();
    let (k, dir) = kept(&p, "swap");
    // another iPod of the same model: another volume serial
    let other = build(&l, None, 14);
    let mut d = MemDisk(other.clone());
    assert!(matches!(write(&mut d, &p, Some(other.len() as u64), &k), Err(WriteError::NotTheSameDisk(_))));
    assert!(d.0 == other);
    // the same disk, another size reported
    let mut d = MemDisk(img.clone());
    assert!(matches!(write(&mut d, &p, Some(img.len() as u64 + 2048), &k), Err(WriteError::NotTheSameDisk(_))));
    assert!(d.0 == img);
    // the same identity, but its firmware changed since the check (a restore
    // in Finder, say): the bytes to change aren't as planned
    let mut changed = img.clone();
    let at = p.regions[1].offset as usize + 2048 / 4 + 16;
    changed[at] ^= 1;
    let mut d = MemDisk(changed.clone());
    assert!(matches!(write(&mut d, &p, None, &k), Err(WriteError::NotTheSameDisk(_))));
    assert!(d.0 == changed);
    // and a restore isn't applied to another disk either
    let mut d = MemDisk(other.clone());
    assert!(restore_with(&mut d, &p, None, &known).is_err());
    assert!(d.0 == other);
    std::fs::remove_dir_all(dir).unwrap();
}

/// M3: a kept plan is put back only onto sectors that hold its old or new
/// bytes, and only when it checks out against the disk and the table
#[test]
fn a_stale_or_planted_backup_writes_nothing() {
    let (_, img) = stock_owner(17);
    let p = plan(&mut MemDisk(img.clone()), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    // a write cut inside the directory sector's changed bytes would be New;
    // make a Mixed disk the honest way: the directory new, one bootloader
    // sector still old (a replace-like Mixed, which would be put back)
    let mut mixed = img.clone();
    let dir_at = p.regions[1].offset as usize;
    mixed[dir_at..dir_at + 2048].copy_from_slice(&p.regions[1].new);
    let b = p.regions[0].offset as usize;
    mixed[b + 2048..b + p.regions[0].new.len()].copy_from_slice(&p.regions[0].new[2048..]);
    assert_eq!(state(&mut MemDisk(mixed.clone()), &p).unwrap(), State::Mixed);
    assert_eq!(recovery_with(&mut MemDisk(mixed.clone()), &p, None, &known), Recovery::PutBack);

    // (a) since then something else changed a sector: foreign, nothing written
    let mut foreign = mixed.clone();
    foreign[b + 4096 + 7] ^= 0x40;
    let mut d = MemDisk(foreign.clone());
    assert!(matches!(recovery_with(&mut d, &p, None, &known), Recovery::Stale { .. }));
    assert!(restore_with(&mut d, &p, None, &known).is_err());
    assert!(d.0 == foreign);

    // (b) planted plans: another region offset, other old bytes for the
    // directory, a bootloader the app doesn't know, a wrong checksum
    let mut moved = p.clone();
    moved.regions[0].offset += 2048;
    let mut bad_old = p.clone();
    bad_old.regions[1].old[100] ^= 1;
    let mut bad_sum = p.clone();
    bad_sum.chksum ^= 1;
    bad_sum.regions[1].new[512 + 28] ^= 1;
    for (what, planted) in [("moved", &moved), ("old directory", &bad_old), ("checksum", &bad_sum)] {
        let mut d = MemDisk(mixed.clone());
        assert!(matches!(recovery_with(&mut d, planted, None, &known), Recovery::Stale { .. }), "{what}");
        assert!(restore_with(&mut d, planted, None, &known).is_err(), "{what}");
        assert!(d.0 == mixed, "{what}");
    }
    // the real table doesn't know the test bootloader
    let mut d = MemDisk(mixed.clone());
    assert!(matches!(recovery(&mut d, &p, None), Recovery::Stale { .. }));
    assert!(restore(&mut d, &p, None).is_err());
    assert!(d.0 == mixed);
    // another disk
    assert_eq!(recovery_with(&mut MemDisk(stock_owner(18).1), &p, None, &known), Recovery::NotThisDisk);
}

/// prepare.rs's recover acts on [`recovery`]'s decision; these are its cases
#[test]
fn recovery_decisions() {
    let (_, img) = stock_owner(19);
    let p = plan(&mut MemDisk(img.clone()), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    let (k, dir) = kept(&p, "recovery");
    let mut new_disk = MemDisk(img.clone());
    write(&mut new_disk, &p, None, &k).unwrap();
    let settle = |s: &str| Recovery::Settle { status: s.into() };
    assert_eq!(recovery_with(&mut MemDisk(img.clone()), &p, None, &known), settle("restored"));
    assert_eq!(recovery_with(&mut new_disk.clone(), &p, None, &known), settle("done"));
    // a first install cut inside its bootloader sectors: the directory is
    // the old one, so nothing is written
    let mut cut = img.clone();
    let b = p.regions[0].offset as usize;
    cut[b..b + 2048].copy_from_slice(&p.regions[0].new[..2048]);
    let mut d = MemDisk(cut.clone());
    assert_eq!(recovery_with(&mut d, &p, None, &known), settle("settled"));
    assert_eq!(restore_with(&mut d, &p, None, &known).unwrap(), Restored::Settled);
    assert!(d.0 == cut, "settling writes nothing");
    // and a new plan on that disk takes the gap's bytes as its "old"
    let again = plan(&mut d, 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    assert_eq!(again.regions[0].old[..2048], p.regions[0].new[..2048]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The helper's add-bootloader, after its argument checks: the same writer
#[test]
fn the_helpers_first_install() {
    let (_, img) = stock_owner(20);
    let serial = plan(&mut MemDisk(img.clone()), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap().volume_serial().unwrap();
    // written, and kept
    let run = scratch("helper-ok");
    let mut d = MemDisk(img.clone());
    let o = first_install(&mut d, 2048, Some(img.len() as u64), &ours(), serial, &run);
    assert_eq!(o.outcome, "written", "{:?}", o.detail);
    assert_eq!(load(&run).unwrap(), o.plan.clone().unwrap());
    assert_eq!(status(&run).as_deref(), Some("done"));
    assert_eq!(state(&mut d, o.plan.as_ref().unwrap()).unwrap(), State::New);
    std::fs::remove_dir_all(&run).unwrap();
    // another music volume than the one the app checked: refused, nothing
    // written, and no serial number in the words (N8)
    let run = scratch("helper-serial");
    let mut d = MemDisk(img.clone());
    let o = first_install(&mut d, 2048, None, &ours(), serial ^ 1, &run);
    assert_eq!(o.outcome, "refused");
    let words = o.detail.clone().unwrap();
    assert!(!words.contains(&format!("{serial:08x}")) && !words.contains(&format!("{:08x}", serial ^ 1)), "{words}");
    assert!(d.0 == img);
    assert!(!run.join("backup.json").exists());
    std::fs::remove_dir_all(&run).unwrap();
    // a bootloader already there: refused
    let present = build(&Layout::owner(0x736000 + 49_000, 0x736000), Some(&bootloader(49_000, 3)), 21);
    let run = scratch("helper-present");
    let mut d = MemDisk(present.clone());
    let o = first_install(&mut d, 2048, None, &ours(), serial, &run);
    assert_eq!(o.outcome, "refused");
    assert!(d.0 == present);
    std::fs::remove_dir_all(&run).unwrap();
    // a mismatch: rolled back; a cut: restore_failed, and the backup stays pending
    let run = scratch("helper-faults");
    for (garble, outcome, st) in [(true, "rolled_back", "restored"), (false, "restore_failed", "writing")] {
        let sub = run.join(outcome);
        let mut d = Faulty::new(img.clone());
        let p = plan(&mut MemDisk(img.clone()), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
        if garble {
            // the plan and the check before writing read it first
            d.garble_read_at = Some((p.regions[0].offset, 2));
        } else {
            d.cut_after = Some(4096);
        }
        let o = first_install(&mut d, 2048, None, &ours(), serial, &sub);
        assert_eq!(o.outcome, outcome);
        assert_eq!(status(&sub).as_deref(), Some(st));
        if garble {
            assert!(d.d.0 == img);
        }
    }
    std::fs::remove_dir_all(&run).unwrap();
    // a link planted in the launch folder (the helper itself refuses a
    // folder that isn't empty; this is one planted after that check): it is
    // never followed, and its target is untouched
    #[cfg(unix)]
    {
        let base = scratch("helper-link");
        let victim = base.join("victim");
        std::fs::write(&victim, b"precious").unwrap();
        let run = base.join("run");
        std::fs::create_dir_all(&run).unwrap();
        std::os::unix::fs::symlink(&victim, run.join("backup.json.tmp")).unwrap();
        let mut d = MemDisk(img.clone());
        let o = first_install(&mut d, 2048, None, &ours(), serial, &run);
        assert_eq!(o.outcome, "written", "{:?}", o.detail);
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
        std::fs::remove_dir_all(&base).unwrap();
    }
}

/// Round 2's probe (N2): a temporary file a crash left doesn't block the
/// backup's status, so it doesn't stay pending for good
#[test]
fn a_leftover_temporary_file_doesnt_block_the_status() {
    let (_, img) = stock_owner(24);
    let p = plan(&mut MemDisk(img), 2048, None, &ours(), Policy::FirstInstallOnly).unwrap();
    let root = scratch("bootwrite-leftover");
    let dir = root.join("20261116-030000");
    keep(&p, &dir).unwrap();
    std::fs::write(dir.join("status.tmp"), b"done").unwrap();
    set_status(&dir, "settled").unwrap();
    assert_eq!(status(&dir).as_deref(), Some("settled"));
    assert!(pending(&root).is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

/// N5: a FIFO where a backup file should be is refused at once, not waited on
#[cfg(unix)]
#[test]
fn a_fifo_in_place_of_the_backup_is_refused_without_waiting() {
    let dir = scratch("bootwrite-fifo");
    let c = std::ffi::CString::new(dir.join("backup.json").to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    std::fs::write(dir.join("backup.json.sha256"), "00  backup.json\n").unwrap();
    let start = std::time::Instant::now();
    assert!(load(&dir).is_err());
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn hex_in_a_backup_is_ascii_only() {
    #[derive(Deserialize)]
    struct H {
        #[serde(with = "hexbytes")]
        v: Vec<u8>,
    }
    assert_eq!(serde_json::from_str::<H>(r#"{"v":"00ff"}"#).unwrap().v, vec![0, 0xff]);
    // a multi-byte character used to split inside a character and panic (L9)
    for bad in [r#"{"v":"0é"}"#, r#"{"v":"éé"}"#, r#"{"v":"0"}"#, r#"{"v":"zz"}"#, r#"{"v":"+1"}"#] {
        assert!(serde_json::from_str::<H>(bad).is_err(), "{bad}");
    }
}
