//! Where a song's own picture is, as RockWheel's parsers place it
//! (lib/rbcodec/metadata in the firmware): the byte range the iPod sums, and
//! the names its folder-image search goes by. A range that differs from the
//! iPod's only costs the iPod a decode: the computer's covers are found by
//! the picture's bytes, never by the song.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// The kind of picture a parser reports (enum mp3_aa_type)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// a picture of another type, whose place a parser may yet keep (ASF)
    Unknown = 0,
    Bmp = 1,
    Png = 2,
    Jpg = 3,
}

/// The picture as the parser places it: `pos` and `size` are the bytes the
/// iPod sums, raw as stored; `unsync` and `base64` how they are stored
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub kind: Kind,
    pub pos: u64,
    pub size: u64,
    pub unsync: bool,
    pub base64: bool,
}

/// What a song's tags give the covers: its picture and its names
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SongTags {
    pub picture: Option<Place>,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub albumartist: Option<String>,
}

/// The formats whose files may hold a picture, by extension, as the
/// firmware's table (metadata.c) names them; `None` for no audio file
pub fn format_of(path: &Path) -> Option<Format> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp3" | "mp2" | "mpa" | "mp1" | "aac" | "tta" => Format::Id3,
        "dsf" | "dff" | "iso" => Format::Dsd,
        "aiff" | "aif" => Format::Aiff,
        "flac" => Format::Flac,
        "m4a" | "m4b" | "mp4" => Format::Mp4,
        "ogg" | "oga" | "opus" | "spx" => Format::Ogg,
        "ape" | "mac" | "wv" | "mpc" => Format::Ape,
        "wma" | "wmv" | "asf" => Format::Asf,
        "wav" | "at3" | "shn" | "sid" | "adx" | "nsf" | "nsfe" | "spc" | "mod" | "sap"
        | "rm" | "ra" | "rmvb" | "cmc" | "cm3" | "cmr" | "cms" | "dmc" | "dlt" | "mpt"
        | "mpd" | "rmt" | "tmc" | "tm8" | "tm2" | "oma" | "aa3" | "mmf" | "au" | "snd"
        | "vox" | "w64" | "a52" | "ac3" | "ay" | "vtx" | "gbs" | "hes" | "sgc" | "vgm"
        | "vgz" | "kss" => Format::NoPicture,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Id3,
    /// dsd.c: DSF's ID3 tag where its header says; DSDIFF and SACD images
    /// have none
    Dsd,
    Aiff,
    Flac,
    Mp4,
    Ogg,
    Ape,
    Asf,
    /// a song the database takes, whose parser reports no picture
    NoPicture,
}

/// The song's tags as the iPod's parser for its format reads them
pub fn read(path: &Path) -> io::Result<SongTags> {
    let mut f = File::open(path)?;
    match format_of(path) {
        Some(Format::Id3) => Ok(id3_at_start(&mut f)?.unwrap_or_default()),
        Some(Format::Dsd) => dsd(&mut f),
        Some(Format::Aiff) => aiff(&mut f),
        Some(Format::Flac) => flac(&mut f),
        Some(Format::Mp4) => mp4(&mut f),
        Some(Format::Ogg) => ogg(&mut f),
        Some(Format::Ape) => ape(&mut f),
        Some(Format::Asf) => asf(&mut f),
        Some(Format::NoPicture) | None => Ok(SongTags::default()),
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn synchsafe(b: &[u8]) -> u32 {
    (b[0] as u32 & 0x7f) << 21 | (b[1] as u32 & 0x7f) << 14 | (b[2] as u32 & 0x7f) << 7 | (b[3] as u32 & 0x7f)
}

fn read_at(f: &mut File, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
    f.seek(SeekFrom::Start(pos))?;
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/* ID3v2 (id3tags.c read_frames()) */

/// id3v2buf and id3v1buf together, as read_frames() fills them on the iPod
/// Video and photo (MEMORYSIZE above 8 MB: ID3V2_BUF_SIZE 1800, id3v1buf 4 × 92)
const ID3_BUFFER: usize = 1800 + 368;
/// ID3V2_MAX_ITEM_SIZE, each frame's room once the tag is read again
const ID3_ITEM_LIMIT: usize = 500;

/// The frames read_frames() keeps in its buffer, by name: how each takes room
#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    Text,
    Comment,
    Picture,
    Lyrics,
    Binary,
}

fn id3_frame(name: &[u8], v22: bool) -> Option<Frame> {
    let n = std::str::from_utf8(name).ok()?;
    let f = if v22 {
        match n {
            "TP1" | "TT2" | "TAL" | "TRK" | "TPA" | "TYE" | "TDA" | "TCM" | "TP2" | "TT1"
            | "TCO" => Frame::Text,
            "COM" => Frame::Comment,
            "PIC" => Frame::Picture,
            "ULT" => Frame::Lyrics,
            _ => return None,
        }
    } else {
        match n {
            "TPE1" | "TIT2" | "TALB" | "TPOS" | "TRCK" | "TDRC" | "TYER" | "TDAT" | "TCOM"
            | "TPE2" | "TIT1" | "TCON" | "TXXX" | "UFID" => Frame::Text,
            "COMM" => Frame::Comment,
            "APIC" => Frame::Picture,
            "USLT" => Frame::Lyrics,
            "RVA2" => Frame::Binary,
            _ => return None,
        }
    };
    Some(f)
}

/// An unsynchronised stream's bytes as written: each 0xff 0x00 is 0xff
fn de_unsync(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len());
    let mut i = 0;
    while i < d.len() {
        out.push(d[i]);
        if d[i] == 0xff && i + 1 < d.len() && d[i + 1] == 0 {
            i += 1;
        }
        i += 1;
    }
    out
}

/// Bytes read through read_unsynched(): `want` of them, the stream's raw
/// length they took back
fn read_unsynched(f: &mut File, want: usize) -> io::Result<(Vec<u8>, u64)> {
    let mut out = Vec::with_capacity(want);
    let mut raw = 0u64;
    let mut prev_ff = false;
    let mut b = [0u8; 1];
    while out.len() < want {
        if f.read(&mut b)? == 0 {
            break;
        }
        raw += 1;
        if prev_ff && b[0] == 0 {
            prev_ff = false;
            continue;
        }
        prev_ff = b[0] == 0xff;
        out.push(b[0]);
    }
    Ok((out, raw))
}

/// A text frame's length in UTF-8, as read_frames() keeps it: the encoding
/// byte, then ISO-8859-1 (each byte above 0x7f two), UTF-16 or UTF-8, trailing
/// spaces off
fn id3_text_len(d: &[u8]) -> usize {
    if d.is_empty() {
        return 0;
    }
    let body = &d[1..];
    let text: String = match d[0] {
        1 | 2 => {
            let mut s = body;
            let mut le = d[0] == 1;
            if s.len() >= 2 && (s[..2] == [0xff, 0xfe] || s[..2] == [0xfe, 0xff]) {
                le = s[0] == 0xff;
                s = &s[2..];
            } else if d[0] == 2 {
                le = false;
            }
            let units: Vec<u16> = s
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) })
                .take_while(|&u| u != 0)
                .collect();
            String::from_utf16_lossy(&units)
        }
        3 => String::from_utf8_lossy(body.split(|&c| c == 0).next().unwrap_or(&[])).into_owned(),
        _ => body.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect(),
    };
    text.trim_end_matches(|c: char| c.is_ascii_whitespace()).len()
}

/// A text frame's string, for the names the folder-image search uses
fn id3_text(d: &[u8]) -> Option<String> {
    if d.is_empty() {
        return None;
    }
    let body = &d[1..];
    let s = match d[0] {
        1 | 2 => {
            let mut s = body;
            let mut le = d[0] == 1;
            if s.len() >= 2 && (s[..2] == [0xff, 0xfe] || s[..2] == [0xfe, 0xff]) {
                le = s[0] == 0xff;
                s = &s[2..];
            } else if d[0] == 2 {
                le = false;
            }
            let units: Vec<u16> = s
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) })
                .take_while(|&u| u != 0)
                .collect();
            String::from_utf16_lossy(&units)
        }
        3 => String::from_utf8_lossy(body.split(|&c| c == 0).next().unwrap_or(&[])).into_owned(),
        _ => body.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect(),
    };
    let s = s.trim_end().to_string();
    (!s.is_empty()).then_some(s)
}

/// An APIC (or v2.2 PIC) frame's start, as read into the buffer: its type and
/// how many of the bytes read are its header, `None` if it isn't a picture
/// or its description's end isn't among them (parsealbumart())
fn apic_header(read: &[u8]) -> Option<(Kind, usize)> {
    if read.is_empty() {
        return None;
    }
    let enc = read[0];
    let mut i = 1;
    let kind;
    if read.len() >= 7 && &read[1..7] == b"image/" {
        i += 6;
        // the MIME type's rest as a whole word, the buffer's nil ending it
        let rest = &read[i..];
        let word = &rest[..rest.iter().position(|&c| c == 0).unwrap_or(rest.len())];
        match word {
            b"jpeg" => {
                kind = Kind::Jpg;
                i += 5;
            }
            b"jpg" => {
                kind = Kind::Jpg;
                i += 4;
            }
            b"png" => {
                kind = Kind::Png;
                i += 4;
            }
            _ => return None,
        }
    } else if read.len() >= 4 {
        // ID3 v2.2: three letters, not a MIME type
        kind = match &read[1..4] {
            b"JPG" => Kind::Jpg,
            b"PNG" => Kind::Png,
            _ => return None,
        };
        i += 3;
    } else {
        return None;
    }
    // the read part ends with a nil the buffer has, at `end`
    let end = read.len();
    // the picture type
    i += 1;
    if enc == 1 || enc == 2 {
        while i + 1 < end && (read[i] != 0 || read[i + 1] != 0) {
            i += 2;
        }
        i += 2;
    } else if i < end {
        match read[i..].iter().position(|&c| c == 0) {
            Some(n) => i += n + 1,
            // strchr() stops at the nil after what was read
            None => i = end + 1,
        }
    } else {
        i = end + 1;
    }
    (i <= end).then_some((kind, i))
}

/// The ID3v2 tag at the file's start, if any: id3tags.c's getid3v2len() and
/// read_frames()
fn id3_at_start(f: &mut File) -> io::Result<Option<SongTags>> {
    let mut h = [0u8; 10];
    if read_at(f, 0, &mut h)? < 10 || &h[..3] != b"ID3" {
        return Ok(None);
    }
    let len = synchsafe(&h[6..10]) as u64 + 10;
    Ok(Some(id3_tag(f, 0, len)?))
}

/// dsd.c get_dsd_metadata(): a DSF file's fmt chunk checked, then the ID3v2
/// tag at the metadata offset its DSD chunk gives; the format by the bytes,
/// whatever the name
fn dsd(f: &mut File) -> io::Result<SongTags> {
    let mut head = [0u8; 28];
    if read_at(f, 0, &mut head)? < 28 || &head[..4] != b"DSD " {
        return Ok(SongTags::default());
    }
    let mut fmt = [0u8; 52];
    let u32at = |b: &[u8], o: usize| le32(&b[o..]);
    let u64at = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    if read_at(f, 28, &mut fmt)? < 52
        || &fmt[..4] != b"fmt "
        || u64at(&fmt, 4) < 52
        || u32at(&fmt, 24) != 2
        || (u32at(&fmt, 32) != 1 && u32at(&fmt, 32) != 8)
        || u32at(&fmt, 44) != 4096
    {
        return Ok(SongTags::default());
    }
    let meta = u64at(&head, 20);
    let mut tag = [0u8; 10];
    if meta == 0 || meta.saturating_add(10) >= f.metadata()?.len() || read_at(f, meta, &mut tag)? < 10 || &tag[..3] != b"ID3" {
        return Ok(SongTags::default());
    }
    id3_tag(f, meta, 10 + synchsafe(&tag[6..10]) as u64)
}

/// An ID3v2 tag of `len` bytes from `start` (its header's first byte)
fn id3_tag(f: &mut File, start: u64, len: u64) -> io::Result<SongTags> {
    let mut tags = SongTags::default();
    if len < 10 {
        return Ok(tags);
    }
    let mut h = [0u8; 10];
    if read_at(f, start, &mut h)? < 10 {
        return Ok(tags);
    }
    let version = h[3];
    if !(2..=4).contains(&version) {
        return Ok(tags);
    }
    let v22 = version == 2;
    let minframe: i64 = if v22 { 8 } else { 12 };
    let global_flags = h[5];
    let global_unsync = global_flags & 0x80 != 0;
    let mut pos = start + 10;
    if global_flags & 0x40 != 0 {
        if version == 3 {
            let mut x = [0u8; 10];
            read_at(f, pos, &mut x)?;
            pos += be32(&x[..4]) as u64 + 4;
        } else if version == 4 {
            let mut x = [0u8; 4];
            read_at(f, pos, &mut x)?;
            pos += synchsafe(&x) as u64;
        }
    }
    let initial_pos = pos;
    let initial_size = len as i64 - 10;
    let mut limit = false;
    // the picture found, as the entry keeps it through a second reading
    let mut picture: Option<Place> = None;
    'pass: loop {
        let mut size = initial_size;
        let mut bufferpos: usize = 0;
        pos = initial_pos;
        f.seek(SeekFrom::Start(pos))?;
        while size >= minframe {
            let mut flags = 0u32;
            let mut header = [0u8; 10];
            let framelen: i64;
            let name: Vec<u8>;
            if !v22 {
                if global_unsync && version <= 3 {
                    let (b, _) = read_unsynched(f, 10)?;
                    if b.len() != 10 {
                        break 'pass;
                    }
                    header.copy_from_slice(&b);
                } else if f.read(&mut header)? != 10 {
                    break 'pass;
                }
                size -= 10;
                flags = (header[8] as u32) << 8 | header[9] as u32;
                framelen = if version >= 4 { synchsafe(&header[4..8]) as i64 } else { be32(&header[4..8]) as i64 };
                name = header[..4].to_vec();
            } else {
                let mut h6 = [0u8; 6];
                if f.read(&mut h6)? != 6 {
                    break 'pass;
                }
                size -= 6;
                framelen = (h6[3] as i64) << 16 | (h6[4] as i64) << 8 | h6[5] as i64;
                header[..6].copy_from_slice(&h6);
                name = h6[..3].to_vec();
            }
            if framelen == 0 {
                if header[0] == 0 && header[1] == 0 && header[2] == 0 {
                    break 'pass;
                }
                continue;
            }
            if framelen < 0 {
                break 'pass;
            }
            let mut framelen = framelen;
            let mut unsync = false;
            if flags != 0 {
                let grouping = if version >= 4 { 0x0040 } else { 0x0020 };
                if flags & grouping != 0 {
                    f.seek(SeekFrom::Current(1))?;
                    framelen -= 1;
                }
                if flags & 0x000c != 0 {
                    size -= framelen;
                    f.seek(SeekFrom::Current(framelen))?;
                    continue;
                }
                if flags & 0x0002 != 0 {
                    unsync = true;
                }
                if version >= 4 && flags & 0x0001 != 0 {
                    let mut x = [0u8; 4];
                    if f.read(&mut x)? != 4 {
                        break 'pass;
                    }
                    framelen -= 4;
                }
            }
            let totframelen = framelen;
            let mut readlen = framelen;
            if readlen >= ID3_BUFFER as i64 - bufferpos as i64 {
                readlen = ID3_BUFFER as i64 - bufferpos as i64 - 1;
            }
            if limit && ID3_ITEM_LIMIT as i64 > 0 && readlen > ID3_ITEM_LIMIT as i64 {
                readlen = ID3_ITEM_LIMIT as i64;
            }
            let kind = id3_frame(&name, v22);
            if let Some(kind) = kind {
                if bufferpos >= ID3_BUFFER - 1 {
                    if limit {
                        break 'pass;
                    }
                    limit = true;
                    continue 'pass;
                }
                let frame_pos = f.stream_position()?;
                let readlen = readlen.max(0) as usize;
                let (mut data, raw) = if global_unsync && version <= 3 {
                    read_unsynched(f, readlen)?
                } else {
                    let mut d = vec![0u8; readlen];
                    let n = f.read(&mut d)?;
                    let mut got = n;
                    while got < readlen {
                        match f.read(&mut d[got..])? {
                            0 => break,
                            k => got += k,
                        }
                    }
                    d.truncate(got);
                    let l = d.len() as u64;
                    (d, l)
                };
                if data.len() != readlen {
                    break 'pass;
                }
                let _ = raw;
                size -= readlen as i64;
                if unsync || (global_unsync && version >= 4) {
                    data = de_unsync(&data);
                }
                let mut stored = data.len();
                match kind {
                    Frame::Comment => {
                        if ID3_BUFFER - bufferpos <= 4 {
                            break 'pass;
                        }
                        if data.len() >= 8 && &data[4..8] == b"iTun" {
                            // iTunes' own comments aren't kept
                            stored = 0;
                        } else {
                            let enc = data.first().copied().unwrap_or(0);
                            let desc = &data[4.min(data.len())..];
                            let off = 3 + if enc == 1 || enc == 2 {
                                let mut i = 0;
                                while i + 1 < desc.len() && (desc[i] != 0 || desc[i + 1] != 0) {
                                    i += 2;
                                }
                                i + 2
                            } else {
                                desc.iter().position(|&c| c == 0).map(|p| p + 1).unwrap_or(desc.len() + 1)
                            };
                            let mut text = vec![enc];
                            if data.len() > off + 1 {
                                text.extend_from_slice(&data[1 + off..]);
                            }
                            stored = id3_text_len(&text).min(ID3_BUFFER - bufferpos - 1);
                        }
                    }
                    Frame::Text => {
                        stored = id3_text_len(&data).min(ID3_BUFFER - bufferpos - 1);
                        let s = id3_text(&data);
                        let n = std::str::from_utf8(&name).unwrap_or("");
                        match n {
                            "TALB" | "TAL" if tags.album.is_none() => tags.album = s,
                            "TPE1" | "TP1" if tags.artist.is_none() => tags.artist = s,
                            "TPE2" | "TP2" if tags.albumartist.is_none() => tags.albumartist = s,
                            _ => {}
                        }
                    }
                    Frame::Lyrics | Frame::Binary | Frame::Picture => {}
                }
                if stored > 0 || matches!(kind, Frame::Picture | Frame::Binary | Frame::Lyrics) {
                    if matches!(kind, Frame::Comment) && stored == 0 {
                        // not kept
                    } else {
                        if kind == Frame::Picture {
                            // the first picture, or a JPEG after one that isn't
                            let had = picture;
                            let wanted = had.map(|p| p.kind != Kind::Jpg).unwrap_or(true);
                            if wanted {
                                if let Some((k, header_len)) = apic_header(&data) {
                                    let raw_header = if unsync || (global_unsync && version <= 3) {
                                        // the raw bytes the header took: a 0x00 after
                                        // each 0xff followed by 0x00 or 0xe0 and above
                                        let mut skip = header_len;
                                        for p in 0..header_len.min(data.len()) {
                                            let next = data.get(p + 1).copied().unwrap_or(0);
                                            if data[p] == 0xff && (next >= 0xe0 || next == 0) {
                                                skip += 1;
                                            }
                                        }
                                        skip
                                    } else {
                                        header_len
                                    };
                                    let psize = totframelen as u64 - header_len as u64;
                                    let new = Place {
                                        kind: k,
                                        pos: frame_pos + raw_header as u64,
                                        size: psize,
                                        unsync: unsync || (global_unsync && version <= 3),
                                        base64: false,
                                    };
                                    if psize > 0 && (had.is_none() || k == Kind::Jpg) {
                                        picture = Some(new);
                                    }
                                }
                            }
                        }
                        if kind != Frame::Lyrics {
                            bufferpos += stored + 1;
                        }
                    }
                }
                // to the next frame
                if (readlen as i64) < totframelen {
                    let rest = totframelen - readlen as i64;
                    if global_unsync && version <= 3 {
                        let (_, raw) = read_unsynched(f, rest as usize)?;
                        size -= raw as i64;
                    } else {
                        f.seek(SeekFrom::Current(rest))?;
                        size -= rest;
                    }
                }
            } else if global_unsync && version <= 3 {
                let (_, raw) = read_unsynched(f, totframelen as usize)?;
                size -= raw as i64;
            } else {
                size -= totframelen;
                f.seek(SeekFrom::Current(totframelen))?;
            }
        }
        break;
    }
    tags.picture = picture;
    Ok(tags)
}

/* FLAC (flac.c, metadata_common.c parse_flac_album_art()) */

/// A PICTURE block's start, as much as was read of it: its type and where
/// its data length is, `None` if it isn't a picture this firmware knows
fn flac_picture_header(buf: &[u8]) -> Option<(Kind, Option<Kind>, usize)> {
    let mut at = 4usize;
    if buf.len() <= at + 4 {
        return None;
    }
    let mime_len = be32(&buf[at..]) as i64;
    if mime_len < 0 || mime_len > buf.len() as i64 - (at as i64 + 4) - 4 {
        return None;
    }
    let mime = &buf[at + 4..at + 4 + mime_len as usize];
    at += 4 + mime_len as usize;
    let kind = match mime {
        b"image/jpeg" | b"image/jpg" => Some(Kind::Jpg),
        b"image/png" => Some(Kind::Png),
        _ => None,
    };
    let desc_len = be32(&buf[at..]) as i64;
    if desc_len < 0 || desc_len > i32::MAX as i64 - (at as i64 + 4 + 16 + 4) {
        return None;
    }
    at += 4 + desc_len as usize + 16;
    Some((kind.unwrap_or(Kind::Bmp), kind, at))
}

/// Vorbis comments' names, for the folder-image search
fn vorbis_names(tags: &mut SongTags, name: &str, value: &str) {
    let v = value.trim_end().to_string();
    if v.is_empty() {
        return;
    }
    match name.to_ascii_lowercase().as_str() {
        "album" if tags.album.is_none() => tags.album = Some(v),
        "artist" if tags.artist.is_none() => tags.artist = Some(v),
        "albumartist" | "album artist" | "ensemble" if tags.albumartist.is_none() => tags.albumartist = Some(v),
        _ => {}
    }
}

fn flac(f: &mut File) -> io::Result<SongTags> {
    let mut tags = SongTags::default();
    if !flac_walk(f, &mut tags, None)? {
        return Ok(SongTags::default());
    }
    Ok(tags)
}

/// flac.c get_flac_metadata()'s walk of the blocks: false where it fails
/// (the file isn't taken then); `value` as vorbis_tags() has it
fn flac_walk(f: &mut File, tags: &mut SongTags, mut value: Option<&mut Vec<u8>>) -> io::Result<bool> {
    let mut h = [0u8; 10];
    let mut pos = 0u64;
    if read_at(f, 0, &mut h)? >= 10 && &h[..3] == b"ID3" {
        pos = synchsafe(&h[6..10]) as u64 + 10;
    }
    let mut magic = [0u8; 4];
    if read_at(f, pos, &mut magic)? < 4 || &magic != b"fLaC" {
        return Ok(false);
    }
    pos += 4;
    let file_len = f.metadata()?.len();
    let mut streaminfo = false;
    loop {
        let mut b = [0u8; 4];
        if read_at(f, pos, &mut b)? < 4 {
            return Ok(streaminfo);
        }
        let last = b[0] & 0x80 != 0;
        let kind = b[0] & 0x7f;
        let len = (b[1] as u64) << 16 | (b[2] as u64) << 8 | b[3] as u64;
        let block = pos + 4;
        if kind == 0 {
            // only one, of 18 bytes or more and less than the path's room,
            // with a frequency
            let mut d = [0u8; 260];
            if streaminfo || !(18..260).contains(&len) || read_at(f, block, &mut d[..len as usize])? < len as usize {
                return Ok(false);
            }
            if (d[10] as u32) << 12 | (d[11] as u32) << 4 | (d[12] as u32) >> 4 == 0 {
                return Ok(false);
            }
            streaminfo = true;
        } else if kind == 4 {
            // its comments, as an Ogg's comment packet with no pages; a
            // METADATA_BLOCK_PICTURE taken as an Ogg's is
            f.seek(SeekFrom::Start(block))?;
            let mut r = OggReader { f: &mut *f, packet_remaining: len as i64, packet_ended: true };
            if !vorbis_tags(&mut r, tags, value.as_deref_mut())? {
                return Ok(streaminfo);
            }
        } else if kind == 6 && len > 0 {
            let have_jpg = tags.picture.map(|p| p.kind == Kind::Jpg).unwrap_or(false);
            if !have_jpg {
                // as much of the block as the path's room (MAX_PATH) holds
                let mut buf = vec![0u8; len.min(260) as usize];
                let n = read_at(f, block, &mut buf)?;
                if n == 0 {
                    return Ok(streaminfo);
                }
                buf.truncate(n);
                if let Some((_, Some(k), at)) = flac_picture_header(&buf) {
                    if (tags.picture.is_none() || k == Kind::Jpg) && (at as u64) + 4 <= len {
                        let mut sz = [0u8; 4];
                        read_at(f, block + at as u64, &mut sz)?;
                        let size = be32(&sz) as u64;
                        if size > 0 && size <= len - (at as u64 + 4) {
                            tags.picture = Some(Place { kind: k, pos: block + at as u64 + 4, size, unsync: false, base64: false });
                        }
                    }
                }
            }
        }
        pos = block + len;
        if last {
            return Ok(true);
        }
        if pos > file_len {
            return Ok(streaminfo);
        }
    }
}

/* AIFF (aiff.c): an ID3 chunk */

fn aiff(f: &mut File) -> io::Result<SongTags> {
    let mut h = [0u8; 12];
    if read_at(f, 0, &mut h)? < 12 || &h[..4] != b"FORM" || (&h[8..12] != b"AIFF" && &h[8..12] != b"AIFC") {
        return Ok(SongTags::default());
    }
    let mut pos = 12u64;
    let end = f.metadata()?.len();
    while pos + 8 <= end {
        let mut c = [0u8; 8];
        read_at(f, pos, &mut c)?;
        let len = be32(&c[4..]) as u64;
        if &c[..4] == b"ID3 " || &c[..4] == b"id3 " {
            // the chunk's size taken for the tag's, as aiff.c does
            return id3_tag(f, pos + 8, len);
        }
        pos += 8 + len + (len & 1);
    }
    Ok(SongTags::default())
}

/* MP4 (mp4.c): moov/udta/meta/ilst/covr */

fn mp4(f: &mut File) -> io::Result<SongTags> {
    let mut tags = SongTags::default();
    let end = f.metadata()?.len();
    mp4_walk(f, 0, end, 0, &mut tags)?;
    Ok(tags)
}

fn mp4_walk(f: &mut File, start: u64, end: u64, depth: u32, tags: &mut SongTags) -> io::Result<()> {
    if depth > 8 {
        return Ok(());
    }
    let mut pos = start;
    while pos + 8 <= end {
        let mut h = [0u8; 16];
        let n = read_at(f, pos, &mut h)?;
        if n < 8 {
            break;
        }
        let mut size = be32(&h) as u64;
        let name = [h[4], h[5], h[6], h[7]];
        let mut head = 8u64;
        if size == 1 && n >= 16 {
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
            head = 16;
        } else if size == 0 {
            size = end - pos;
        }
        if size < head || pos + size > end {
            break;
        }
        let body = pos + head;
        let body_end = pos + size;
        match &name {
            b"moov" | b"udta" | b"ilst" => mp4_walk(f, body, body_end, depth + 1, tags)?,
            b"meta" => mp4_walk(f, body + 4, body_end, depth + 1, tags)?,
            b"covr" => mp4_covr(f, body, body_end, size - head, tags)?,
            [0xa9, b'a', b'l', b'b'] => tags.album = tags.album.take().or(mp4_text(f, body, body_end)?),
            [0xa9, b'A', b'R', b'T'] => tags.artist = tags.artist.take().or(mp4_text(f, body, body_end)?),
            b"aART" => tags.albumartist = tags.albumartist.take().or(mp4_text(f, body, body_end)?),
            _ => {}
        }
        pos = body_end;
    }
    Ok(())
}

fn mp4_text(f: &mut File, body: u64, end: u64) -> io::Result<Option<String>> {
    if end < body + 16 {
        return Ok(None);
    }
    let mut d = vec![0u8; (end - body).min(1024) as usize];
    let n = read_at(f, body, &mut d)?;
    d.truncate(n);
    if d.len() < 16 || &d[4..8] != b"data" {
        return Ok(None);
    }
    let l = (be32(&d) as usize).min(d.len());
    let s = String::from_utf8_lossy(&d[16..l]).trim_end().to_string();
    Ok((!s.is_empty()).then_some(s))
}

fn mp4_covr(f: &mut File, start: u64, end: u64, size: u64, tags: &mut SongTags) -> io::Result<()> {
    let jpeg = |b: &[u8]| b.len() >= 3 && b[..3] == [0xff, 0xd8, 0xff];
    let png = |b: &[u8]| b.len() >= 8 && b[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut found: Option<Place> = None;
    let mut at = start;
    while at + 24 <= end {
        let mut h = [0u8; 24];
        if read_at(f, at, &mut h)? < 24 {
            break;
        }
        let data_size = be32(&h) as u64;
        let image = &h[16..];
        if data_size < 24 || data_size > end - at || &h[4..8] != b"data" {
            if at == start && jpeg(image) {
                found = Some(Place { kind: Kind::Jpg, pos: at + 16, size: size - 16, unsync: false, base64: false });
            } else if at == start && png(image) {
                found = Some(Place { kind: Kind::Png, pos: at + 16, size: size - 16, unsync: false, base64: false });
            }
            break;
        }
        let kind = if jpeg(image) { Some(Kind::Jpg) } else if png(image) { Some(Kind::Png) } else { None };
        if kind == Some(Kind::Jpg) || (kind == Some(Kind::Png) && found.is_none()) {
            found = Some(Place { kind: kind.unwrap(), pos: at + 16, size: data_size - 16, unsync: false, base64: false });
        }
        if kind == Some(Kind::Jpg) {
            break;
        }
        at += data_size;
    }
    if found.is_some() {
        tags.picture = found;
    }
    Ok(())
}

/* APEv2 (ape.c read_ape_tags()): APE, WavPack, Musepack */

fn ape(f: &mut File) -> io::Result<SongTags> {
    let mut tags = SongTags::default();
    let len = f.metadata()?.len();
    // the footer at the end, or before an ID3v1 tag
    let mut after = 0u64;
    let mut footer = [0u8; 32];
    loop {
        if len < 32 + after {
            return Ok(tags);
        }
        read_at(f, len - 32 - after, &mut footer)?;
        if &footer[..8] == b"APETAGEX" {
            break;
        }
        if after != 0 {
            return Ok(tags);
        }
        after = 128;
        let mut t = [0u8; 3];
        if len < 128 || read_at(f, len - 128, &mut t)? < 3 || &t != b"TAG" {
            return Ok(tags);
        }
    }
    let version = le32(&footer[8..]);
    let tag_len = le32(&footer[12..]) as u64;
    let items = le32(&footer[16..]);
    if version != 2000 || items == 0 || tag_len <= 32 || tag_len + after > len {
        return Ok(tags);
    }
    let mut pos = len - tag_len - after;
    let mut remaining = tag_len - 32;
    for _ in 0..items {
        if remaining < 8 {
            break;
        }
        let mut h = [0u8; 8];
        if read_at(f, pos, &mut h)? < 8 {
            break;
        }
        let item_len = le32(&h) as u64;
        let flags = le32(&h[4..]);
        pos += 8;
        remaining -= 8;
        // the name, to its nil, within what's left
        let mut name = Vec::new();
        let mut b = [0u8; 1];
        let mut r = 0u64;
        while r < remaining {
            if read_at(f, pos + r, &mut b)? < 1 {
                return Ok(tags);
            }
            r += 1;
            if b[0] == 0 {
                break;
            }
            name.push(b[0]);
        }
        pos += r;
        remaining = remaining.saturating_sub(r + item_len);
        let name = String::from_utf8_lossy(&name).to_string();
        if flags & 0x06 == 0 {
            let mut v = vec![0u8; item_len.min(1024) as usize];
            let n = read_at(f, pos, &mut v)?;
            v.truncate(n);
            vorbis_names(&mut tags, &name, &String::from_utf8_lossy(&v));
        } else if name.eq_ignore_ascii_case("cover art (front)") {
            // a file name to its nil, then the picture
            let mut v = vec![0u8; item_len.min(4096) as usize];
            let n = read_at(f, pos, &mut v)?;
            v.truncate(n);
            let r = v.iter().position(|&c| c == 0).map(|p| p + 1).unwrap_or(item_len as usize) as u64;
            let mut magic = [0u8; 4];
            if item_len - r.min(item_len) >= 4 {
                read_at(f, pos + r, &mut magic)?;
            }
            let kind = if magic[..3] == [0xff, 0xd8, 0xff] {
                Some(Kind::Jpg)
            } else if magic[..2] == [0x42, 0x4d] {
                Some(Kind::Bmp)
            } else if magic == [0x89, 0x50, 0x4e, 0x47] {
                Some(Kind::Png)
            } else {
                None
            };
            if let Some(k) = kind {
                tags.picture = Some(Place { kind: k, pos: pos + r, size: item_len - r, unsync: false, base64: false });
            }
        }
        pos += item_len;
    }
    Ok(tags)
}

/* Ogg Vorbis, Opus and Speex (ogg.c, vorbis.c): METADATA_BLOCK_PICTURE */

/// vorbis.c's struct ogg_file: one packet read through its pages, lazily
struct OggReader<'a> {
    f: &'a mut File,
    packet_remaining: i64,
    packet_ended: bool,
}

impl OggReader<'_> {
    fn page_header(&mut self) -> io::Result<bool> {
        let mut h = [0u8; 27];
        if self.f.read(&mut h)? != 27 || &h[..4] != b"OggS" {
            return Ok(false);
        }
        let mut table_left = h[26] as usize;
        self.packet_remaining = 0;
        let mut seg = vec![0u8; table_left];
        if self.f.read(&mut seg)? != table_left {
            return Ok(false);
        }
        for (i, &s) in seg.iter().enumerate() {
            self.packet_remaining += s as i64;
            if s < 255 {
                self.packet_ended = true;
                table_left = seg.len() - i - 1;
                let _ = table_left;
                break;
            }
        }
        Ok(true)
    }

    /// ogg_file_read(): up to `size` bytes of the packet (None: skipped),
    /// how many; -1 for a page that can't be read, or for nothing at all
    /// left of a packet that has ended
    fn read(&mut self, mut buf: Option<&mut [u8]>, mut size: usize) -> io::Result<i64> {
        let mut done = 0i64;
        let mut count = -1i64;
        loop {
            if self.packet_remaining <= 0 {
                if self.packet_ended {
                    break;
                }
                if !self.page_header()? {
                    count = -1;
                    break;
                }
            }
            count = size.min(self.packet_remaining as usize) as i64;
            match buf.as_deref_mut() {
                Some(b) => {
                    let off = done as usize;
                    count = self.f.read(&mut b[off..off + count as usize])? as i64;
                }
                None => {
                    self.f.seek(SeekFrom::Current(count))?;
                }
            }
            if count <= 0 {
                break;
            }
            size -= count as usize;
            done += count;
            self.packet_remaining -= count;
            if size == 0 {
                break;
            }
        }
        Ok(if count < 0 { count } else { done })
    }

    fn int32(&mut self) -> io::Result<Option<u32>> {
        let mut b = [0u8; 4];
        Ok((self.read(Some(&mut b), 4)? == 4).then(|| le32(&b)))
    }

    /// file_read_string(): up to `room - 1` bytes kept, to `eos` if given
    fn string(&mut self, room: usize, eos: Option<u8>, mut size: i64) -> io::Result<(Vec<u8>, i64)> {
        let mut out = Vec::new();
        let mut read = 0i64;
        while size > 0 {
            let mut c = [0u8; 1];
            if self.read(Some(&mut c), 1)? != 1 {
                return Ok((out, -1));
            }
            read += 1;
            size -= 1;
            if eos == Some(c[0]) {
                break;
            }
            if out.len() + 1 < room {
                out.push(c[0]);
            } else if eos.is_none() {
                // no point in reading more: the rest skipped
                if self.read(None, size as usize)? < 0 {
                    return Ok((out, -1));
                }
                read += size;
                break;
            }
        }
        Ok((out, read))
    }
}

/// vorbis.c read_vorbis_tags(), for Ogg and for FLAC's comment block: the
/// names into `tags`, and the first METADATA_BLOCK_PICTURE it takes, its
/// place; with `value`, that comment's whole value too, for its picture.
/// false where read_vorbis_tags() returns 0: FLAC reads no further blocks.
fn vorbis_tags(r: &mut OggReader, tags: &mut SongTags, mut value: Option<&mut Vec<u8>>) -> io::Result<bool> {
    let file_len = r.f.metadata()?.len();
    // the vendor's string skipped
    let Some(vlen) = r.int32()? else { return Ok(false) };
    if r.read(None, vlen as usize)? < 0 {
        return Ok(false);
    }
    // int32_t's, as vorbis.c reads them: a negative count or length reads
    // nothing
    let Some(count) = r.int32()? else { return Ok(false) };
    for _ in 0..(count as i32).max(0) {
        if r.packet_remaining <= 0 {
            break;
        }
        let Some(len) = r.int32()? else { return Ok(false) };
        let len = len as i32 as i64;
        // TAG_NAME_LENGTH
        let (name, nread) = r.string(32, Some(b'='), len)?;
        if nread < 0 {
            return Ok(false);
        }
        let left = len - nread;
        let before = r.f.stream_position()?;
        let picture = tags.picture.is_none() && String::from_utf8_lossy(&name).eq_ignore_ascii_case("METADATA_BLOCK_PICTURE");
        // into the path's room (MAX_PATH); the picture's whole, when asked,
        // as far as the file goes
        let (text, vread, whole) = if picture && value.is_some() {
            let want = (left.max(0) as u64).min(file_len.saturating_sub(before)) as usize;
            let mut v = vec![0u8; want];
            let n = r.read(Some(&mut v), want)?;
            if n < left {
                return Ok(false);
            }
            (v[..v.len().min(259)].to_vec(), n, Some(v))
        } else {
            let (t, n) = r.string(260, None, left)?;
            (t, n, None)
        };
        if vread < 0 {
            return Ok(false);
        }
        if picture {
            let after = r.f.stream_position()?;
            let d = base64_decode(&text[..text.len().min(vread as usize).min(259)]);
            if let Some((_, Some(k), at)) = flac_picture_header(&d) {
                let b64 = base64_size(at + 4) as u64;
                if b64 < after - before {
                    tags.picture = Some(Place { kind: k, pos: before + b64, size: after - (before + b64), unsync: false, base64: true });
                    if let (Some(out), Some(w)) = (value.as_deref_mut(), whole) {
                        *out = w;
                    }
                }
            }
            continue;
        }
        vorbis_names(tags, &String::from_utf8_lossy(&name), &String::from_utf8_lossy(&text));
    }
    // to the block's end (FLAC's)
    if r.packet_remaining > 0 {
        let rest = r.packet_remaining as usize;
        if r.read(None, rest)? < 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// the picture's bytes from a METADATA_BLOCK_PICTURE comment's whole value
fn block_picture(value: &[u8]) -> Option<Vec<u8>> {
    let d = base64_decode(value);
    let (_, Some(_), at) = flac_picture_header(&d)? else { return None };
    let size = be32(d.get(at..at + 4)?) as usize;
    Some(d.get(at + 4..at + 4 + size)?.to_vec())
}

fn base64_decode(input: &[u8]) -> Vec<u8> {
    let code = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            b'/' | b'-' => 63,
            _ => return None,
        })
    };
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let (mut val, mut i) = (0u32, 0usize);
    while i < input.len() {
        if input[i] == b'=' {
            match i & 3 {
                2 => out.push((val >> 4) as u8),
                3 => {
                    out.push((val >> 10) as u8);
                    out.push((val >> 2) as u8);
                }
                _ => {}
            }
            break;
        }
        let Some(c) = code(input[i]) else { break };
        val = (val << 6) | c;
        i += 1;
        if i & 3 == 0 {
            out.push((val >> 16) as u8);
            out.push((val >> 8) as u8);
            out.push(val as u8);
            val = 0;
        }
    }
    out
}

fn base64_size(n: usize) -> usize {
    n.div_ceil(3) * 4
}

/// The picture of a song whose comment holds it as base64 (Ogg, or FLAC's
/// comment block): its image's bytes, from the whole of the comment the
/// iPod's place is in
pub fn base64_picture_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut f = File::open(path)?;
    let mut tags = SongTags::default();
    let mut value = Vec::new();
    match format_of(path) {
        Some(Format::Ogg) => {
            let Some((start, _)) = ogg_start(&mut f)? else { return Ok(None) };
            let mut r = OggReader { f: &mut f, packet_remaining: 0, packet_ended: false };
            if !ogg_init(&mut r, start)? {
                return Ok(None);
            }
            vorbis_tags(&mut r, &mut tags, Some(&mut value))?;
        }
        Some(Format::Flac) => {
            flac_walk(&mut f, &mut tags, Some(&mut value))?;
        }
        _ => return Ok(None),
    }
    Ok(if tags.picture.map(|p| p.base64).unwrap_or(false) { block_picture(&value) } else { None })
}

/// where the comment header's page begins, and which codec it's of
fn ogg_start(f: &mut File) -> io::Result<Option<(u64, u8)>> {
    let mut b = [0u8; 92];
    if read_at(f, 0, &mut b)? < 92 || &b[..4] != b"OggS" {
        return Ok(None);
    }
    Ok(if &b[29..35] == b"vorbis" {
        Some((58, 0))
    } else if &b[28..36] == b"Speex   " {
        Some((28 + le32(&b[60..]) as u64, 1))
    } else if &b[28..36] == b"OpusHead" {
        Some((47, 2))
    } else {
        None
    })
}

/// ogg_file_init(): the comment packet's start, past its type and name
fn ogg_init(r: &mut OggReader, start: u64) -> io::Result<bool> {
    let codec = {
        let mut b = [0u8; 92];
        read_at(r.f, 0, &mut b)?;
        if &b[29..35] == b"vorbis" { 0 } else if &b[28..36] == b"Speex   " { 1 } else { 2 }
    };
    r.f.seek(SeekFrom::Start(start))?;
    if !r.page_header()? {
        return Ok(false);
    }
    match codec {
        0 => {
            let mut b = [0u8; 7];
            Ok(r.read(Some(&mut b), 7)? == 7 && b[0] == 3)
        }
        2 => {
            let mut b = [0u8; 8];
            Ok(r.read(Some(&mut b), 8)? == 8 && &b == b"OpusTags")
        }
        _ => Ok(true),
    }
}

fn ogg(f: &mut File) -> io::Result<SongTags> {
    let mut tags = SongTags::default();
    let Some((start, _)) = ogg_start(f)? else { return Ok(tags) };
    let mut r = OggReader { f, packet_remaining: 0, packet_ended: false };
    if !ogg_init(&mut r, start)? {
        return Ok(tags);
    }
    vorbis_tags(&mut r, &mut tags, None)?;
    Ok(tags)
}

/* ASF/WMA (asf.c): WM/Picture in the extended content description */

const ASF_HEADER: [u8; 16] = [0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c];
const ASF_EXTENDED: [u8; 16] = [0x40, 0xa4, 0xd0, 0xd2, 0x07, 0xe3, 0xd2, 0x11, 0x97, 0xf0, 0x00, 0xa0, 0xc9, 0x5e, 0xa8, 0x50];

fn utf16le(d: &[u8]) -> String {
    let u: Vec<u16> = d.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).take_while(|&u| u != 0).collect();
    String::from_utf16_lossy(&u)
}

fn asf(f: &mut File) -> io::Result<SongTags> {
    let mut tags = SongTags::default();
    let mut h = [0u8; 30];
    if read_at(f, 0, &mut h)? < 30 || h[..16] != ASF_HEADER {
        return Ok(tags);
    }
    let header_size = u64::from_le_bytes(h[16..24].try_into().unwrap());
    let objects = le32(&h[24..]);
    let file_len = f.metadata()?.len();
    if header_size < 30 {
        return Ok(SongTags::default());
    }
    // asf_parse_header(): the objects must fill the header exactly, or the
    // file has no tags at all, and isn't in the database
    let mut left = header_size - 30;
    let mut pos = 30u64;
    let mut walked = 0u32;
    while walked < objects {
        if left < 24 {
            break;
        }
        let mut o = [0u8; 24];
        if read_at(f, pos, &mut o)? < 24 {
            break;
        }
        let size = u64::from_le_bytes(o[16..24].try_into().unwrap());
        if size > left || size < 24 {
            break;
        }
        if o[..16] == ASF_EXTENDED {
            // no more than the file has, whatever the object says
            let mut d = vec![0u8; (size - 24).min(file_len.saturating_sub(pos + 24)) as usize];
            let got = read_at(f, pos + 24, &mut d)?;
            d.truncate(got);
            asf_extended(&d, pos + 24, &mut tags);
        }
        pos += size;
        left -= size;
        walked += 1;
    }
    if walked != objects || left != 0 {
        return Ok(SongTags::default());
    }
    Ok(tags)
}

/// The Extended Content Description object's descriptors, `d` read from
/// `start` in the file
fn asf_extended(d: &[u8], start: u64, tags: &mut SongTags) {
    if d.len() < 2 {
        return;
    }
    let count = u16::from_le_bytes([d[0], d[1]]) as usize;
    let mut at = 2usize;
    for _ in 0..count {
        if at + 2 > d.len() {
            break;
        }
        let nlen = u16::from_le_bytes([d[at], d[at + 1]]) as usize;
        at += 2;
        if at + nlen + 4 > d.len() {
            break;
        }
        let name = utf16le(&d[at..at + nlen]);
        at += nlen;
        let vtype = u16::from_le_bytes([d[at], d[at + 1]]);
        let vlen = u16::from_le_bytes([d[at + 2], d[at + 3]]) as usize;
        at += 4;
        if at + vlen > d.len() {
            break;
        }
        let v = &d[at..at + vlen];
        match (name.as_str(), vtype) {
            ("WM/AlbumTitle", 0) => tags.album = Some(utf16le(v)).filter(|s| !s.is_empty()),
            ("WM/AlbumArtist", 0) => tags.albumartist = Some(utf16le(v)).filter(|s| !s.is_empty()),
            // its picture type (1 byte), size (4), MIME type and description
            // (UTF-16, each ending in two nils) and the picture: of any
            // picture type, the last taken
            ("WM/Picture", 1) if vlen >= 5 => {
                let pic_size = le32(&v[1..]) as u64;
                if pic_size <= vlen as u64 - 5 {
                    // its MIME type from 32 bytes on, read whatever the
                    // value's length, compared exactly
                    let mime = utf16le(&d[at + 5..(at + 5 + 32).min(d.len())]);
                    let kind = match mime.as_str() {
                        "image/jpeg" | "image/jpg" => Kind::Jpg,
                        "image/png" => Kind::Png,
                        _ => Kind::Unknown,
                    };
                    let after = start + (at + vlen) as u64;
                    if kind != Kind::Unknown {
                        tags.picture = Some(Place { kind, pos: after - pic_size, size: pic_size, unsync: false, base64: false });
                    } else if let Some(p) = tags.picture.as_mut() {
                        // the type is the later picture's, the place the
                        // earlier one's
                        p.kind = Kind::Unknown;
                    }
                }
            }
            _ => {}
        }
        at += vlen;
    }
}
