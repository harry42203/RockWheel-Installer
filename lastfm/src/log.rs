//! The iPod's `/.scrobbler.log`: Audioscrobbler Portable Player Logging 1.1.
//!
//! The header is `#AUDIOSCROBBLER/1.1`, `#TZ/UNKNOWN` or `#TZ/UTC`, and
//! `#CLIENT/…` (plus the column row `#ARTIST\t#ALBUM…` that Rockbox's plugin
//! writes). Every other line is one play, tab-separated: artist, album, title,
//! track number, length in seconds, `L` or `S`, the start time in seconds since
//! 1970, the MusicBrainz track id. Album, track number and MusicBrainz id may
//! be empty. An artist may itself start with `#` ("#1 Dads"): any line with a
//! play's shape is a play. The format has no escapes: a writer strips tabs and
//! line breaks from the values (RockWheel turns them into spaces), so a tab
//! always separates fields. The text is UTF-8; writers add no BOM, but one is
//! accepted.
//!
//! A line that doesn't fit is reported and skipped, never fatal.

use serde::Serialize;

pub const LOG_NAME: &str = ".scrobbler.log";

/// What the log's start times mean
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TzMode {
    /// `#TZ/UNKNOWN`: the player's clock, local time written as if it were UTC
    Unknown,
    /// `#TZ/UTC`: real seconds since 1970
    Utc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Rating {
    /// Listened: a scrobble
    L,
    /// Skipped: never sent
    S,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Header {
    /// `1.1` from `#AUDIOSCROBBLER/1.1`
    pub version: Option<String>,
    pub tz: TzMode,
    /// `RockWheel <version>` from `#CLIENT/…`
    pub client: Option<String>,
}

/// One well-formed line
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Play {
    /// 1-based line number in the file
    pub line_no: usize,
    /// The line's bytes without its line break: what the ledger's key is made of
    #[serde(skip)]
    pub raw: Vec<u8>,
    pub artist: String,
    pub album: Option<String>,
    pub title: String,
    pub track: Option<u32>,
    /// Seconds; 0 when the player didn't know
    pub length: u32,
    pub rating: Rating,
    /// The start time as written; see [`Play::tz`]
    pub timestamp: i64,
    pub tz: TzMode,
    pub mbid: Option<String>,
}

/// A line that was skipped, and why
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub line_no: usize,
    pub reason: String,
    /// The line, shortened, with tabs shown as `⇥`
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLog {
    pub header: Header,
    pub plays: Vec<Play>,
    pub problems: Vec<Problem>,
    /// Notes about the file as a whole (no header, an unknown `#TZ/`)
    pub warnings: Vec<String>,
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The column row Rockbox's own scrobbler plugin writes under its header
const ROCKBOX_COLUMNS: &[u8] = b"#ARTIST\t#ALBUM\t#TITLE\t";

pub fn parse(bytes: &[u8]) -> ParsedLog {
    let body = bytes.strip_prefix(BOM).unwrap_or(bytes);
    let mut header = Header { version: None, tz: TzMode::Unknown, client: None };
    let mut saw_tz = false;
    let mut plays = Vec::new();
    let mut problems = Vec::new();
    let mut warnings = Vec::new();

    let mut pos = 0usize;
    let mut line_no = 0usize;
    while pos < body.len() {
        line_no += 1;
        let (line, next, terminated) = match body[pos..].iter().position(|&b| b == b'\n') {
            Some(i) => (&body[pos..pos + i], pos + i + 1, true),
            None => (&body[pos..], body.len(), false),
        };
        pos = next;
        let line = line.strip_suffix(b"\r").unwrap_or(line);

        // Header lines have no tab; a "#…" line with tabs is a play (or a
        // broken line), never silently a comment
        if line.first() == Some(&b'#') && !line.contains(&b'\t') {
            let text = String::from_utf8_lossy(line);
            if let Some(v) = text.strip_prefix("#AUDIOSCROBBLER/") {
                header.version = Some(v.trim().to_string());
                continue;
            } else if let Some(v) = text.strip_prefix("#TZ/") {
                // A #TZ/ line further down (two logs joined) governs the lines after it
                header.tz = match v.trim() {
                    "UTC" => TzMode::Utc,
                    "UNKNOWN" => TzMode::Unknown,
                    other => {
                        warnings.push(format!(
                            "line {line_no}: unknown time zone \"{}\", read as local time",
                            shorten(other)
                        ));
                        TzMode::Unknown
                    }
                };
                saw_tz = true;
                continue;
            } else if let Some(v) = text.strip_prefix("#CLIENT/") {
                header.client = Some(v.trim().to_string());
                continue;
            }
        }
        if line.starts_with(ROCKBOX_COLUMNS) {
            continue;
        }
        if line.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        if !terminated {
            // The player writes whole lines; one without its \n was cut off
            // (power loss, full disk), and a cut start time would still parse.
            problems.push(problem(line_no, "the last line is cut off (no line break)", line));
            continue;
        }
        match parse_line(line, line_no, header.tz) {
            Ok(p) => plays.push(p),
            Err(reason) => problems.push(problem(line_no, &reason, line)),
        }
    }
    // An empty log (as the helper leaves it) has no header to miss
    let has_lines = !plays.is_empty() || !problems.is_empty();
    if has_lines && header.version.is_none() {
        warnings.push("no #AUDIOSCROBBLER header; read as version 1.1".to_string());
    }
    if has_lines && !saw_tz {
        warnings.push("no #TZ/ header; start times read as local time".to_string());
    }
    ParsedLog { header, plays, problems, warnings }
}

fn parse_line(line: &[u8], line_no: usize, tz: TzMode) -> Result<Play, String> {
    let text = std::str::from_utf8(line).map_err(|_| "not UTF-8 text".to_string())?;
    let f: Vec<&str> = text.split('\t').collect();
    // 8 fields; a 1.0 writer may leave out the last one (MusicBrainz id) with its tab
    if f.len() != 8 && f.len() != 7 {
        return Err(format!("{} fields instead of 8", f.len()));
    }
    let artist = f[0].trim();
    let title = f[2].trim();
    if artist.is_empty() {
        return Err("no artist".to_string());
    }
    if title.is_empty() {
        return Err("no title".to_string());
    }
    let length: u32 =
        f[4].trim().parse().map_err(|_| format!("length \"{}\" is not a number", shorten(f[4])))?;
    let rating = match f[5].trim() {
        "L" => Rating::L,
        "S" => Rating::S,
        other => return Err(format!("rating \"{}\" is neither L nor S", shorten(other))),
    };
    let timestamp: i64 = f[6]
        .trim()
        .parse()
        .ok()
        .filter(|&t: &i64| t > 0)
        .ok_or_else(|| format!("start time \"{}\" is not a number", shorten(f[6])))?;
    Ok(Play {
        line_no,
        raw: line.to_vec(),
        artist: artist.to_string(),
        album: Some(f[1].trim()).filter(|s| !s.is_empty()).map(str::to_string),
        title: title.to_string(),
        track: track_number(f[3]),
        length,
        rating,
        timestamp,
        tz,
        mbid: f.get(7).and_then(|m| mbid(m)),
    })
}

/// "3", "03", "3/12" → 3; empty, 0 or anything else → none (optional field)
fn track_number(s: &str) -> Option<u32> {
    let s = s.trim();
    let n = s.split('/').next().unwrap_or("");
    n.parse::<u32>().ok().filter(|&n| n > 0)
}

/// A MusicBrainz id is a UUID; anything else is left out rather than sent
fn mbid(s: &str) -> Option<String> {
    let s = s.trim();
    let ok = s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        });
    ok.then(|| s.to_ascii_lowercase())
}

fn problem(line_no: usize, reason: &str, line: &[u8]) -> Problem {
    Problem {
        line_no,
        reason: reason.to_string(),
        text: shorten(&String::from_utf8_lossy(line).replace('\t', "⇥")),
    }
}

fn shorten(s: &str) -> String {
    const MAX: usize = 120;
    if s.chars().count() <= MAX {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(MAX).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of the owner's log from RockWheel 1.5 (2026-11-15): header,
    /// then L lines with an empty MusicBrainz id after a trailing tab. The
    /// names here are made up.
    const OWNER_SHAPE: &[u8] = b"#AUDIOSCROBBLER/1.1\n#TZ/UNKNOWN\n\
#CLIENT/RockWheel 0c02f94422M-261115\n\
Some Band\tAn Album\tA Song, With Commas & Marks!\t1\t200\tL\t1794741049\t\n\
Another Band\tSecond Album\tEverywhere\t3\t211\tL\t1794741249\t\n";

    #[test]
    fn owners_line_shape() {
        let log = parse(OWNER_SHAPE);
        assert!(log.problems.is_empty(), "{:?}", log.problems);
        assert!(log.warnings.is_empty(), "{:?}", log.warnings);
        assert_eq!(log.header.version.as_deref(), Some("1.1"));
        assert_eq!(log.header.tz, TzMode::Unknown);
        assert_eq!(log.header.client.as_deref(), Some("RockWheel 0c02f94422M-261115"));
        assert_eq!(log.plays.len(), 2);
        let p = &log.plays[0];
        assert_eq!(p.line_no, 4);
        assert_eq!(p.artist, "Some Band");
        assert_eq!(p.album.as_deref(), Some("An Album"));
        assert_eq!(p.title, "A Song, With Commas & Marks!");
        assert_eq!(p.track, Some(1));
        assert_eq!(p.length, 200);
        assert_eq!(p.rating, Rating::L);
        assert_eq!(p.timestamp, 1794741049);
        assert_eq!(p.mbid, None);
        assert_eq!(p.raw, b"Some Band\tAn Album\tA Song, With Commas & Marks!\t1\t200\tL\t1794741049\t");
        assert_eq!(log.plays[1].line_no, 5);
        assert_eq!(log.plays[1].track, Some(3));
    }

    #[test]
    fn utf8_optional_fields_and_s_lines() {
        let log = parse(
            "#AUDIOSCROBBLER/1.1\n#TZ/UTC\n#CLIENT/RockWheel x\n\
             Полный Бак\t\tПесня Ж\t\t60\tL\t1794735149\t\n\
             Björk\tPost\tArmy of Me\t0\t234\tS\t1794735300\tB9E3B1A5-0000-4000-8000-0123456789AB\n\
             Muse\tAbsolution\tHysteria\t3/12\t227\tL\t1794735600\tnot-a-uuid?\n"
                .as_bytes(),
        );
        assert!(log.problems.is_empty(), "{:?}", log.problems);
        assert_eq!(log.header.tz, TzMode::Utc);
        let p = &log.plays;
        assert_eq!(p[0].artist, "Полный Бак");
        assert_eq!(p[0].album, None);
        assert_eq!(p[0].track, None);
        assert_eq!(p[0].tz, TzMode::Utc);
        assert_eq!(p[1].rating, Rating::S);
        assert_eq!(p[1].track, None);
        assert_eq!(p[1].mbid.as_deref(), Some("b9e3b1a5-0000-4000-8000-0123456789ab"));
        assert_eq!(p[2].track, Some(3));
        assert_eq!(p[2].mbid, None);
    }

    #[test]
    fn malformed_lines_are_reported_not_fatal() {
        let mut bytes = b"#AUDIOSCROBBLER/1.1\n#TZ/UNKNOWN\n#CLIENT/RockWheel x\n".to_vec();
        bytes.extend_from_slice(b"Good\tA\tOne\t1\t100\tL\t1794741049\t\n"); // 4
        bytes.extend_from_slice(b"Too\tfew\tfields\n"); // 5
        bytes.extend_from_slice(b"\tA\tNo artist\t1\t100\tL\t1794741049\t\n"); // 6
        bytes.extend_from_slice(b"Art\tA\t\t1\t100\tL\t1794741049\t\n"); // 7
        bytes.extend_from_slice(b"Art\tA\tT\t1\tlong\tL\t1794741049\t\n"); // 8
        bytes.extend_from_slice(b"Art\tA\tT\t1\t100\tX\t1794741049\t\n"); // 9
        bytes.extend_from_slice(b"Art\tA\tT\t1\t100\tL\tsoon\t\n"); // 10
        bytes.extend_from_slice(b"Art\tA\tT\t1\t100\tL\t-5\t\n"); // 11
        bytes.extend_from_slice(b"Bad \xFF\xFE bytes\tA\tT\t1\t100\tL\t1794741049\t\n"); // 12
        bytes.extend_from_slice(b"Tab\tin\tthe\ttitle\t1\t100\tL\t1794741049\t\n"); // 13
        bytes.extend_from_slice(b"\n   \n"); // 14, 15: blank, ignored
        bytes.extend_from_slice(b"Good\tA\tTwo\t2\t100\tL\t1794741300\t\r\n"); // 16, CRLF
        bytes.extend_from_slice(b"Cut\tA\tThree\t3\t100\tL\t17947"); // 17, no \n
        let log = parse(&bytes);
        let lines: Vec<usize> = log.problems.iter().map(|p| p.line_no).collect();
        assert_eq!(lines, vec![5, 6, 7, 8, 9, 10, 11, 12, 13, 17]);
        assert_eq!(log.plays.len(), 2);
        assert_eq!(log.plays[1].line_no, 16);
        assert_eq!(log.plays[1].raw, b"Good\tA\tTwo\t2\t100\tL\t1794741300\t");
        assert!(log.problems[7].reason.contains("UTF-8"));
        assert!(log.problems[9].reason.contains("cut off"));
        assert!(log.problems[0].text.contains('⇥'));
    }

    #[test]
    fn rockbox_plugin_header_bom_and_seven_fields() {
        let mut bytes = BOM.to_vec();
        bytes.extend_from_slice(
            b"#AUDIOSCROBBLER/1.1\n#TZ/UNKNOWN\n#CLIENT/Rockbox ipodvideo 4.0\n\
#ARTIST\t#ALBUM\t#TITLE\t#TRACKNUM\t#LENGTH\t#RATING\t#TIMESTAMP\t#MUSICBRAINZ_TRACKID\n\
Metallica\tMetallica\tEnter Sandman\t1\t365\tL\t1143374412\n",
        );
        let log = parse(&bytes);
        assert!(log.problems.is_empty(), "{:?}", log.problems);
        assert_eq!(log.plays.len(), 1);
        assert_eq!(log.plays[0].mbid, None);
        assert_eq!(log.header.client.as_deref(), Some("Rockbox ipodvideo 4.0"));
    }

    #[test]
    fn headerless_and_unknown_zone() {
        let log = parse(b"A\tB\tC\t1\t100\tL\t1794741049\t\n");
        assert_eq!(log.plays.len(), 1);
        assert_eq!(log.plays[0].tz, TzMode::Unknown);
        assert_eq!(log.warnings.len(), 2);

        let log = parse(b"#AUDIOSCROBBLER/1.1\n#TZ/GMT+3\n#CLIENT/x\nA\tB\tC\t1\t100\tL\t1794741049\t\n");
        assert_eq!(log.plays[0].tz, TzMode::Unknown);
        assert!(log.warnings[0].contains("GMT+3"));
    }

    #[test]
    fn only_a_header_and_empty() {
        let h = b"#AUDIOSCROBBLER/1.1\n#TZ/UNKNOWN\n#CLIENT/RockWheel x\n";
        let log = parse(h);
        assert!(log.plays.is_empty() && log.problems.is_empty() && log.warnings.is_empty());
        // Review 2, N5: an emptied log warns about nothing
        for empty in [&b""[..], b"\n", b"\r\n\n"] {
            let log = parse(empty);
            assert!(log.plays.is_empty() && log.problems.is_empty());
            assert!(log.warnings.is_empty(), "{:?}", log.warnings);
        }
    }

    #[test]
    fn a_later_tz_line_governs_the_lines_after_it() {
        let log = parse(
            b"#AUDIOSCROBBLER/1.1\n#TZ/UNKNOWN\n#CLIENT/x\nA\tB\tC\t1\t100\tL\t1794741049\t\n\
#AUDIOSCROBBLER/1.1\n#TZ/UTC\n#CLIENT/y\nD\tE\tF\t1\t100\tL\t1794741300\t\n",
        );
        assert_eq!(log.plays[0].tz, TzMode::Unknown);
        assert_eq!(log.plays[1].tz, TzMode::Utc);
        assert_eq!(log.header.client.as_deref(), Some("y"));
    }

    /// Review 1, M2 (probe P6): artists that start with '#' are plays, right
    /// under the header too; a '#' line that is neither is reported
    #[test]
    fn artists_starting_with_a_hash_are_plays() {
        let log = parse(
            b"#AUDIOSCROBBLER/1.1\n#TZ/UNKNOWN\n#CLIENT/RockWheel x\n\
#1 Dads\tGolden Repair\tCaution\t1\t200\tL\t1794815500\t\n\
Artist 0\tAlbum\tSong 0\t1\t200\tL\t1794815800\t\n\
#####\tAlbum\tTitle\t2\t200\tL\t1794816100\t\n\
#TZ/UTC\tAn Album\tA Title\t3\t200\tS\t1794816200\t\n\
# a stray comment\n",
        );
        let artists: Vec<&str> = log.plays.iter().map(|p| p.artist.as_str()).collect();
        assert_eq!(artists, vec!["#1 Dads", "Artist 0", "#####", "#TZ/UTC"]);
        assert_eq!(log.plays[0].line_no, 4);
        // An artist named like a header line doesn't change the zone
        assert_eq!(log.header.tz, TzMode::Unknown);
        assert_eq!(log.problems.len(), 1);
        assert_eq!(log.problems[0].line_no, 8);
        assert!(log.warnings.is_empty(), "{:?}", log.warnings);
    }
}
