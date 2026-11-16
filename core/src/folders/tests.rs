//! Playlist folders without Music or iTunes: the answers are fixtures in the
//! shape the scripts' AppleScript and PowerShell give (install.sh and
//! install.ps1's stub test of 1.3: a nested folder, a name with a line break,
//! Hangul, ids whose low half is negative in COM), and the file is written to
//! folders in the temporary directory and to FAT32 image files.

use super::*;
use crate::testvol::{scratch, snapshot, FatVolume, Faulty};
use crate::volume::DirVolume;

/// What osascript prints for install.sh's AppleScript: the text, a linefeed
/// after each line, then osascript's own newline. "every user playlist"
/// includes folders, so a nested folder has a playlist line too.
const MUSIC_ANSWER: &str = "folder 1A2B3C4DFFFFFFFF - 2024\n\
folder 0000000500000006 1A2B3C4DFFFFFFFF Road\n\
trips\n\
folder 000000090000000B - 드라이브 & Café\n\
playlist 0000000500000006 1A2B3C4DFFFFFFFF\n\
playlist 32B4356EADC7D959 1A2B3C4DFFFFFFFF\n\
playlist 000000090000000A 0000000500000006\n\
\n";

/// The file RockWheel gets for it, byte for byte
const MUSIC_FILE: &str = "# Playlist folders from Music, written by the RockWheel app\n\
folder 1A2B3C4DFFFFFFFF - 2024\n\
folder 0000000500000006 1A2B3C4DFFFFFFFF Road trips\n\
folder 000000090000000B - 드라이브 & Café\n\
playlist 0000000500000006 1A2B3C4DFFFFFFFF\n\
playlist 32B4356EADC7D959 1A2B3C4DFFFFFFFF\n\
playlist 000000090000000A 0000000500000006\n";

fn folder(id: &str, parent: Option<&str>, name: &str) -> Line {
    Line::Folder { id: id.into(), parent: parent.map(Into::into), name: name.into() }
}

fn playlist(id: &str, parent: &str) -> Line {
    Line::Playlist { id: id.into(), parent: parent.into() }
}

#[test]
fn parses_musics_answer() {
    let f = parse(MUSIC_ANSWER).unwrap();
    assert_eq!(
        f.lines,
        vec![
            folder("1A2B3C4DFFFFFFFF", None, "2024"),
            folder("0000000500000006", Some("1A2B3C4DFFFFFFFF"), "Road trips"),
            folder("000000090000000B", None, "드라이브 & Café"),
            playlist("0000000500000006", "1A2B3C4DFFFFFFFF"),
            playlist("32B4356EADC7D959", "1A2B3C4DFFFFFFFF"),
            playlist("000000090000000A", "0000000500000006"),
        ]
    );
    assert_eq!(f.folder_count(), 3);
    assert_eq!(f.playlist_count(), 3);
}

#[test]
fn the_files_bytes() {
    let bytes = render(Source::Music, &parse(MUSIC_ANSWER).unwrap());
    assert_eq!(String::from_utf8(bytes.clone()).unwrap(), MUSIC_FILE);
    assert_ne!(&bytes[..3], b"\xEF\xBB\xBF", "no byte order mark");
    assert!(!bytes.contains(&b'\r'), "LF only");
    assert_eq!(bytes.last(), Some(&b'\n'));
    // the Hangul stays UTF-8
    assert!(bytes.windows("드라이브".len()).any(|w| w == "드라이브".as_bytes()));

    // iTunes names itself in the header; nothing else differs
    let it = render(Source::ITunes, &parse(MUSIC_ANSWER).unwrap());
    let it = String::from_utf8(it).unwrap();
    assert!(it.starts_with("# Playlist folders from iTunes, written by the RockWheel app\n"));
    assert_eq!(it.split_once('\n').unwrap().1, MUSIC_FILE.split_once('\n').unwrap().1);
}

#[test]
fn no_folders_is_the_header_alone() {
    // osascript prints a lone newline for an empty answer
    let f = parse("\n").unwrap();
    assert_eq!(f, Folders::default());
    assert_eq!(render(Source::Music, &f), Source::Music.header().as_bytes());
    assert_eq!(parse("").unwrap(), Folders::default());
}

#[test]
fn line_breaks_in_names() {
    // AppleScript's `return` is CR: it becomes a space; CRLF line ends are taken too
    let f = parse("folder 0000000000000001 - A\rB\r\nplaylist 0000000000000002 0000000000000001\r\n").unwrap();
    assert_eq!(f.lines, vec![folder("0000000000000001", None, "A B"), playlist("0000000000000002", "0000000000000001")]);
    // a name broken over three lines, one of which starts like a record but isn't one
    let f = parse("folder 0000000000000001 - one\nfolder two\nthree\n").unwrap();
    assert_eq!(f.lines, vec![folder("0000000000000001", None, "one folder two three")]);
    // an empty name
    let f = parse("folder 0000000000000001 -\nfolder 0000000000000002 - \n").unwrap();
    assert_eq!(f.lines, vec![folder("0000000000000001", None, ""), folder("0000000000000002", None, "")]);
}

#[test]
fn anything_else_is_refused() {
    for bad in [
        "hello\n",
        // a playlist line can't continue a name: it would be the scripts' record
        "playlist 0000000000000002\n",
        "playlist 0000000000000002 0000000000000001 extra\n",
        "playlist 0000000000000002 -\n",
        "folder 00000000000000 - short id\n",
        "folder 000000000000000G - not hex\n",
        "folder 0000000000000001 nope name\n",
        // after a playlist, nothing continues
        "folder 0000000000000001 - A\nplaylist 0000000000000002 0000000000000001\nstray\n",
    ] {
        assert!(matches!(parse(bad), Err(ParseError::Unexpected { .. })), "{bad:?}");
    }
    assert_eq!(parse("x\n"), Err(ParseError::Unexpected { line: 1 }));
    // lower-case hex is an id too: RockWheel reads either
    assert!(parse("playlist abcdefabcdefabcd 0123456789abcdef\n").is_ok());
}

#[test]
fn a_long_name_is_cut_to_fit_rockwheels_line() {
    let long = "é".repeat(300);
    let f = Folders { lines: vec![folder("0000000000000001", None, &long), folder("0000000000000002", None, "short")] };
    let bytes = render(Source::Music, &f);
    let text = String::from_utf8(bytes).expect("cut between characters");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[1].len() <= MAX_LINE, "{}", lines[1].len());
    assert!(lines[1].len() >= MAX_LINE - 1, "as much as fits: {}", lines[1].len());
    assert!(lines[1].starts_with("folder 0000000000000001 - éé"));
    assert_eq!(lines[2], "folder 0000000000000002 - short");
    // one that fits exactly is left whole
    let exact = "x".repeat(MAX_LINE - "folder 0000000000000001 - ".len());
    let f = Folders { lines: vec![folder("0000000000000001", None, &exact)] };
    assert!(String::from_utf8(render(Source::Music, &f)).unwrap().ends_with(&format!("{exact}\n")));
}

#[test]
fn powershells_hex() {
    let hex: String = MUSIC_ANSWER.bytes().map(|b| format!("{b:02X}")).collect();
    assert_eq!(parse_hex(&hex).unwrap(), parse(MUSIC_ANSWER).unwrap());
    assert_eq!(parse_hex(&format!("  {}\r\n", hex.to_lowercase())).unwrap(), parse(MUSIC_ANSWER).unwrap());
    // install.ps1's empty answer: a lone LF
    assert_eq!(parse_hex("0A").unwrap(), Folders::default());
    assert_eq!(parse_hex("0"), Err(ParseError::BadHex));
    assert_eq!(parse_hex("zz"), Err(ParseError::BadHex));
    assert_eq!(parse_hex("FF0A"), Err(ParseError::NotUtf8));
    // a console's text in place of the digits isn't taken for folders
    assert_eq!(parse_hex("folder"), Err(ParseError::BadHex));
}

#[test]
fn osascripts_errors() {
    let refused = "6:53: execution error: Not authorized to send Apple events to Music. (-1743)\n";
    assert_eq!(osascript_error_number(refused), Some(-1743));
    assert_eq!(osascript_failure(refused), ReadError::NotAllowed);
    assert_eq!(osascript_failure("execution error: Music got an error: AppleEvent timed out. (-1712)"), ReadError::NoAnswer);
    assert!(matches!(osascript_failure("execution error: Music got an error: Can’t get folder playlist. (-1728)"), ReadError::Failed { .. }));
    assert!(matches!(osascript_failure("something else"), ReadError::Failed { .. }));
    assert_eq!(osascript_error_number("(x)"), None);
}

#[test]
fn powershells_errors() {
    assert!(matches!(powershell_failure(Some(10), "Class not registered"), ReadError::NoITunes { .. }));
    assert!(matches!(powershell_failure(Some(11), "boom"), ReadError::Failed { .. }));
    assert!(matches!(powershell_failure(Some(1), ""), ReadError::Failed { .. }));
    assert!(matches!(powershell_failure(None, ""), ReadError::Failed { .. }));
}

#[test]
fn the_powershell_script_is_ascii() {
    // PowerShell 5.1 reads a script without a byte order mark in the
    // system's code page: ASCII reads the same in all of them
    assert!(POWERSHELL.is_ascii());
    assert!(!POWERSHELL.starts_with('\u{feff}'));
}

#[test]
fn the_shipped_script_is_checked() {
    let d = scratch("folders-script");
    let path = d.join(SCRIPT_NAME);
    // the file the setup installs: the same bytes as the built-in text
    std::fs::write(&path, POWERSHELL).unwrap();
    assert_eq!(check_script(&path), Ok(()));
    // damaged, longer, stale or missing: refused before PowerShell runs
    for bad in [
        POWERSHELL.replace("exit 10", "exit 0"),
        format!("{POWERSHELL}\nWrite-Output 'more'\n"),
        POWERSHELL[..POWERSHELL.len() - 1].to_string(),
    ] {
        std::fs::write(&path, &bad).unwrap();
        assert!(matches!(check_script(&path), Err(ReadError::Failed { ref detail }) if detail.contains(SCRIPT_NAME)));
    }
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(check_script(&path), Err(ReadError::Failed { .. })));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_scripts_read_and_release() {
    // the snippet only reads, and lets go of iTunes before it ends
    for word in ["ReleaseComObject", "finally", "LibrarySource.Playlists", "exit 10", "exit $code"] {
        assert!(POWERSHELL.contains(word), "{word}");
    }
    for verb in ["Delete", "Add", "Set-", ".Name ="] {
        assert!(!POWERSHELL.contains(&format!("$it.{verb}")) && !POWERSHELL.contains(&format!("$p{verb}")), "{verb}");
    }
    // the AppleScript only reads too: `set` only ever sets its own variables
    for line in APPLESCRIPT.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("set ") {
            assert!(rest.starts_with("out to") || rest.starts_with("par to"), "{line}");
        }
    }
}

/// A child that never reads a large input still ends at the limit: the input
/// is written on a thread of its own
#[cfg(unix)]
#[test]
fn a_child_that_never_reads_ends_at_the_limit() {
    use std::time::{Duration, Instant};
    let mut cmd = std::process::Command::new("/bin/sleep");
    cmd.arg("30");
    let t = Instant::now();
    let ran = run_with_limit(cmd, &vec![b'x'; 4 << 20], Duration::from_secs(1)).unwrap();
    assert!(ran.timed_out);
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    // and one that reads it all and answers
    let ran = run_with_limit(std::process::Command::new("/usr/bin/wc"), &vec![b'x'; 1 << 20], Duration::from_secs(30)).unwrap();
    assert_eq!(ran.code, Some(0));
    assert!(String::from_utf8_lossy(&ran.stdout).contains("1048576"));
}

fn with_rockbox(name: &str) -> (std::path::PathBuf, DirVolume) {
    let d = scratch(&format!("folders-{name}"));
    std::fs::create_dir_all(d.join(".rockbox")).unwrap();
    let v = DirVolume::new(&d);
    (d, v)
}

#[test]
fn writes_the_file_in_place() {
    let (d, vol) = with_rockbox("write");
    std::fs::write(d.join(FILE), "old").unwrap();
    std::fs::write(d.join(".rockbox/._playlist_folders.txt"), "mac").unwrap();
    let bytes = render(Source::Music, &parse(MUSIC_ANSWER).unwrap());
    write(&vol, &bytes).unwrap();
    assert_eq!(std::fs::read(d.join(FILE)).unwrap(), bytes);
    assert!(!d.join(TEMP).exists());
    assert!(!d.join(".rockbox/._playlist_folders.txt").exists());
    // twice is the same
    write(&vol, &bytes).unwrap();
    assert_eq!(std::fs::read(d.join(FILE)).unwrap(), bytes);
    std::fs::remove_dir_all(&d).unwrap();
}

/// An empty answer (Music's library not loaded yet, another library) writes
/// nothing: the iPod keeps its folders
#[test]
fn an_answer_without_folders_writes_nothing() {
    let (d, vol) = with_rockbox("empty");
    let old = render(Source::Music, &parse(MUSIC_ANSWER).unwrap());
    std::fs::write(d.join(FILE), &old).unwrap();
    for answer in ["\n", ""] {
        let f = parse(answer).unwrap();
        assert_eq!(bring(&vol, Source::Music, &f).unwrap(), Brought::NoFolders);
        assert_eq!(std::fs::read(d.join(FILE)).unwrap(), old, "the iPod's file as it was");
        assert!(!d.join(TEMP).exists());
    }
    // no file on the iPod yet: none is made
    std::fs::remove_file(d.join(FILE)).unwrap();
    assert_eq!(bring(&vol, Source::ITunes, &Folders::default()).unwrap(), Brought::NoFolders);
    assert!(!d.join(FILE).exists());
    // folders: written, and counted
    let f = parse(MUSIC_ANSWER).unwrap();
    assert_eq!(bring(&vol, Source::Music, &f).unwrap(), Brought::Written { folders: 3, playlists: 3 });
    assert_eq!(std::fs::read(d.join(FILE)).unwrap(), old);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn no_rockwheel_no_file() {
    let d = scratch("folders-none");
    let vol = DirVolume::new(&d);
    assert!(matches!(write(&vol, b"x"), Err(WriteError::NoRockbox)));
    assert!(std::fs::read_dir(&d).unwrap().next().is_none(), "nothing written");
    // a file named .rockbox isn't the folder
    std::fs::write(d.join(".rockbox"), "").unwrap();
    assert!(matches!(write(&vol, b"x"), Err(WriteError::NoRockbox)));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_cut_leaves_the_old_file() {
    let (d, inner) = with_rockbox("cut");
    std::fs::write(d.join(FILE), "old").unwrap();
    let (vol, faults) = Faulty::new(inner);
    let bytes = render(Source::Music, &parse(MUSIC_ANSWER).unwrap());
    faults.borrow_mut().cut_after = Some(20);
    assert!(matches!(write(&vol, &bytes), Err(WriteError::Io(_))));
    assert_eq!(std::fs::read(d.join(FILE)).unwrap(), b"old", "the old file stays whole");
    // reconnected: the next try replaces it, and no temporary file is left
    {
        let mut f = faults.borrow_mut();
        f.cut = false;
        f.cut_after = None;
    }
    write(&vol, &bytes).unwrap();
    assert_eq!(std::fs::read(d.join(FILE)).unwrap(), bytes);
    assert!(!d.join(TEMP).exists());
    std::fs::remove_dir_all(&d).unwrap();
}

/// A cut inside FAT's rename: the old file gone, the new one whole under its
/// temporary name. That one is kept, and the next write puts it in place.
#[test]
fn a_cut_inside_the_rename_keeps_the_new_file() {
    let d = scratch("folders-fat-rename");
    let img = d.join("ipod.img");
    let vol = FatVolume::format(&img, 40 * 1024 * 1024);
    vol.create_dir_all(".rockbox").unwrap();
    write(&vol, b"old\n").unwrap();
    let bytes = render(Source::Music, &parse(MUSIC_ANSWER).unwrap());
    vol.cut_inside_rename_of.replace(Some(FILE.to_string()));
    assert!(matches!(write(&vol, &bytes), Err(WriteError::Io(_))));
    // reconnected
    vol.gone.set(false);
    assert_eq!(vol.stat(FILE).unwrap(), None);
    assert_eq!(snapshot(&vol, ".rockbox").get(TEMP), Some(&bytes), "the new file, whole");
    write(&vol, &bytes).unwrap();
    let files = snapshot(&vol, ".rockbox");
    assert_eq!(files.get(FILE), Some(&bytes));
    assert_eq!(files.len(), 1, "{:?}", files.keys());
    vol.close();
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn on_a_fat32_image() {
    let d = scratch("folders-fat");
    let img = d.join("ipod.img");
    let vol = FatVolume::format(&img, 40 * 1024 * 1024);
    vol.create_dir_all(".rockbox").unwrap();
    let bytes = render(Source::ITunes, &parse(MUSIC_ANSWER).unwrap());
    write(&vol, b"older").unwrap();
    write(&vol, &bytes).unwrap();
    vol.close();
    // what a fresh mount of the image reads
    let vol = FatVolume::open(&img);
    let files = snapshot(&vol, ".rockbox");
    assert_eq!(files.len(), 1, "{:?}", files.keys());
    assert_eq!(files.get(FILE), Some(&bytes));
    vol.close();
    std::fs::remove_dir_all(&d).unwrap();
}

/// install.sh's AppleScript isn't run here (it would read the person's own
/// Music library); osascript runs scripts that only return a fixture, through
/// the same code
#[cfg(target_os = "macos")]
mod osascript {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn reads_an_answer_in_utf8() {
        let script = "return \"folder 1A2B3C4DFFFFFFFF - 2024\" & linefeed & \
            \"folder 0000000500000006 1A2B3C4DFFFFFFFF Road\" & linefeed & \"trips\" & linefeed & \
            \"folder 000000090000000B - 드라이브 & Café\" & linefeed & \
            \"playlist 0000000500000006 1A2B3C4DFFFFFFFF\" & linefeed & \
            \"playlist 32B4356EADC7D959 1A2B3C4DFFFFFFFF\" & linefeed & \
            \"playlist 000000090000000A 0000000500000006\" & linefeed\n";
        let got = read_with_osascript(script, Duration::from_secs(30)).unwrap();
        assert_eq!(got, parse(MUSIC_ANSWER).unwrap());
        // osascript's empty answer
        assert_eq!(read_with_osascript("return \"\"\n", Duration::from_secs(30)).unwrap(), Folders::default());
    }

    #[test]
    fn a_refusal_and_other_errors() {
        let refused = "error \"Not authorized to send Apple events to Music.\" number -1743\n";
        assert_eq!(read_with_osascript(refused, Duration::from_secs(30)), Err(ReadError::NotAllowed));
        let timeout = "error \"AppleEvent timed out.\" number -1712\n";
        assert_eq!(read_with_osascript(timeout, Duration::from_secs(30)), Err(ReadError::NoAnswer));
        let other = read_with_osascript("error \"boom\" number -50\n", Duration::from_secs(30));
        assert!(matches!(other, Err(ReadError::Failed { ref detail }) if detail.contains("boom")), "{other:?}");
        let junk = read_with_osascript("return \"hello\"\n", Duration::from_secs(30));
        assert!(matches!(junk, Err(ReadError::Unreadable(_))), "{junk:?}");
    }

    #[test]
    fn no_answer_in_time_ends_it() {
        let t = Instant::now();
        assert_eq!(read_with_osascript("delay 20\n", Duration::from_secs(1)), Err(ReadError::NoAnswer));
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    }

    /// The script that does run against Music compiles, without running.
    /// osacompile reads Music's scripting dictionary to do that, so it is
    /// left to a run by hand, and only with the owner's go-ahead:
    /// `cargo test -p rw-core -- --ignored compiles`
    #[test]
    #[ignore = "reads Music's scripting dictionary: ask the owner before running it"]
    fn install_shs_script_compiles() {
        let d = scratch("folders-compile");
        let out = d.join("f.scpt");
        let mut cmd = std::process::Command::new("/usr/bin/osacompile");
        cmd.arg("-o").arg(&out);
        let ran = run_with_limit(cmd, APPLESCRIPT.as_bytes(), Duration::from_secs(60)).unwrap();
        assert_eq!(ran.code, Some(0), "{}", String::from_utf8_lossy(&ran.stderr));
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// install.ps1's snippet under PowerShell 7 with iTunes stubbed, run from a
/// file with `-File` as the app runs it, when pwsh is there (RW_PWSH, or the
/// owner's Mac's preview build). PowerShell 5.1 and the real COM object are
/// for the PC run.
mod powershell {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn pwsh() -> Option<PathBuf> {
        let p = std::env::var_os("RW_PWSH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/local/microsoft/powershell/7-preview/pwsh"));
        p.is_file().then_some(p)
    }

    /// The 1.3 stub test's fake iTunes, with a ReleaseComObject that notes the call
    const FAKE: &str = r#"
function New-FakePlaylist($kind, $special, $name, $hi, $lo, $parent) {
    return [pscustomobject]@{ Kind = $kind; SpecialKind = $special; Name = $name; Parent = $parent; Hi = $hi; Lo = $lo }
}
$f1 = New-FakePlaylist 2 4 '2024' 0x1A2B3C4D -1 $null
$f2 = New-FakePlaylist 2 4 "Road`ntrips" 5 6 $f1
$f3 = New-FakePlaylist 2 4 '드라이브 & Café' 9 11 $null
$pl = @(
    (New-FakePlaylist 1 0 'Library' 1 1 $null),
    $f1, $f2, $f3,
    (New-FakePlaylist 2 0 'In 2024' 0x32B4356E -1379411623 $f1),
    (New-FakePlaylist 2 0 'Top level' 7 8 $null),
    (New-FakePlaylist 2 0 'Nested' 9 10 $f2))
$fake = [pscustomobject]@{ LibrarySource = [pscustomobject]@{ Playlists = $pl } }
$fake | Add-Member ScriptMethod ITObjectPersistentIDHigh { param($o) return [int]$o.Hi }
$fake | Add-Member ScriptMethod ITObjectPersistentIDLow { param($o) return [int]$o.Lo }
function New-Object { param([Parameter(Position=0)][string]$TypeName, [Parameter(Position=1)]$ArgumentList, [string]$ComObject)
    if ($ComObject -eq 'iTunes.Application') { return $fake }
    if ($ComObject) { throw 'no COM here' }
    if ($null -ne $ArgumentList) { return Microsoft.PowerShell.Utility\New-Object -TypeName $TypeName -ArgumentList $ArgumentList }
    return Microsoft.PowerShell.Utility\New-Object -TypeName $TypeName
}
"#;

    /// The script with a stub before it, as a file for `-File`
    fn script_file(name: &str, stub: &str) -> (PathBuf, PathBuf) {
        let d = scratch(&format!("folders-ps-{name}"));
        let f = d.join(SCRIPT_NAME);
        std::fs::write(&f, format!("{stub}{POWERSHELL}")).unwrap();
        (d, f)
    }

    #[test]
    fn the_snippet_with_a_fake_itunes() {
        let Some(exe) = pwsh() else {
            eprintln!("no pwsh: skipped");
            return;
        };
        let (d, f) = script_file("fake", FAKE);
        let got = read_with_powershell(&exe, &f, Duration::from_secs(120)).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        // the order is iTunes': folders and playlists as they come
        assert_eq!(
            got.lines,
            vec![
                folder("1A2B3C4DFFFFFFFF", None, "2024"),
                folder("0000000500000006", Some("1A2B3C4DFFFFFFFF"), "Road trips"),
                folder("000000090000000B", None, "드라이브 & Café"),
                playlist("32B4356EADC7D959", "1A2B3C4DFFFFFFFF"),
                playlist("000000090000000A", "0000000500000006"),
            ]
        );
    }

    #[test]
    fn no_itunes_and_a_failing_itunes() {
        let Some(exe) = pwsh() else {
            eprintln!("no pwsh: skipped");
            return;
        };
        let none = "function New-Object { param([string]$ComObject) throw 'Retrieving the COM class factory failed: 80040154 Class not registered' }\n";
        let (d, f) = script_file("none", none);
        let got = read_with_powershell(&exe, &f, Duration::from_secs(120));
        std::fs::remove_dir_all(&d).unwrap();
        assert!(matches!(got, Err(ReadError::NoITunes { ref detail }) if detail.contains("80040154")), "{got:?}");
        // iTunes throws while the playlists are read: exit 11, nothing parsed
        let broken = r#"
$fake = [pscustomobject]@{ LibrarySource = [pscustomobject]@{ Playlists = @([pscustomobject]@{ Kind = 2; SpecialKind = 4; Name = 'x'; Parent = $null }) } }
$fake | Add-Member ScriptMethod ITObjectPersistentIDHigh { param($o) throw 'iTunes is busy' }
$fake | Add-Member ScriptMethod ITObjectPersistentIDLow { param($o) throw 'iTunes is busy' }
$fake | Add-Member ScriptMethod GetITObjectPersistentIDs { param($o, $h, $l) throw 'iTunes is busy' }
function New-Object { param([Parameter(Position=0)][string]$TypeName, [string]$ComObject)
    if ($ComObject) { return $fake }
    return Microsoft.PowerShell.Utility\New-Object -TypeName $TypeName
}
"#;
        let (d, f) = script_file("broken", broken);
        let got = read_with_powershell(&exe, &f, Duration::from_secs(120));
        std::fs::remove_dir_all(&d).unwrap();
        assert!(matches!(got, Err(ReadError::Failed { ref detail }) if detail.contains("busy")), "{got:?}");
    }
}
