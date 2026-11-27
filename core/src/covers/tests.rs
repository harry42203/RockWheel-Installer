//! The covers' engine against values the firmware gives: its sums, sizes,
//! rounding and colours, its parsers' places, its folder search, and runs on
//! folders standing for an iPod.

use super::*;
use std::fs;
use std::sync::atomic::AtomicBool;

/// a folder of its own for a test, empty
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rw-core-covers-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// a folder standing for a RockWheel iPod of this target
fn ipod(name: &str, target: &str, features: &str) -> PathBuf {
    let root = scratch(name);
    fs::create_dir_all(root.join(".rockbox")).unwrap();
    fs::write(
        root.join(".rockbox/rockbox-info.txt"),
        format!("Target: {target}\nVersion: test\nFeatures: {features}\n"),
    )
    .unwrap();
    root
}

const FEATURES: &str = "albumart:covers_inbox:lcd_color";

fn jpeg(w: u32, h: u32, seed: u8) -> Vec<u8> {
    use image::ImageEncoder;
    let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % w) as u8 ^ seed, (i / w) as u8, seed.wrapping_mul(3)]).collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .write_image(&px, w, h, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

/// a JPEG of noise, whose entropy-coded data has many 0xff bytes
fn noise_jpeg(w: u32, h: u32, seed: u32) -> Vec<u8> {
    use image::ImageEncoder;
    let mut x = seed.wrapping_mul(2_654_435_761).max(1);
    let px: Vec<u8> = (0..w * h * 3)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
        .write_image(&px, w, h, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    use image::ImageEncoder;
    let px: Vec<u8> = (0..w * h).flat_map(|_| rgba).collect();
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out).write_image(&px, w, h, image::ExtendedColorType::Rgba8).unwrap();
    out
}

fn id3_frame(frames: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
    frames.extend_from_slice(id);
    frames.extend_from_slice(&(data.len() as u32).to_be_bytes());
    frames.extend_from_slice(&[0, 0]);
    frames.extend_from_slice(data);
}

/// an MP3's ID3v2.3 tag with an APIC of these bytes, and where they start
fn id3_song(mime: &str, picture: &[u8], album: Option<&str>) -> (Vec<u8>, u64) {
    let mut frames = Vec::new();
    if let Some(a) = album {
        let mut t = vec![0u8];
        t.extend_from_slice(a.as_bytes());
        id3_frame(&mut frames, b"TALB", &t);
    }
    let mut apic = vec![0u8];
    apic.extend_from_slice(mime.as_bytes());
    apic.extend_from_slice(&[0, 3, 0]);
    let pos = 10 + frames.len() + 10 + apic.len();
    apic.extend_from_slice(picture);
    id3_frame(&mut frames, b"APIC", &apic);
    let n = frames.len() as u32;
    let mut tag = b"ID3\x03\x00\x00".to_vec();
    tag.extend_from_slice(&[(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]);
    tag.extend_from_slice(&frames);
    // an MPEG frame's header after it, and silence
    tag.extend_from_slice(&[0xff, 0xfb, 0x90, 0x64]);
    tag.resize(tag.len() + 413, 0);
    (tag, pos as u64)
}

fn no_stop() -> AtomicBool {
    AtomicBool::new(false)
}

fn opts(free: u64) -> Options {
    Options { dry_run: false, maker: "test".into(), free_bytes: Some(free) }
}

/// the header's side and the entries' (size, crc) of an inbox file, its CRCs
/// and size checked
fn inbox_entries(path: &Path) -> (u32, Vec<(u32, u32)>) {
    let d = fs::read(path).unwrap();
    let u = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    assert_eq!((u(0), u(4)), (0x4943_5752, 1));
    assert_eq!(u(24) as usize, d.len());
    assert_eq!(inbox::crc32(&d[..60]), u(60));
    let n = u(20) as usize;
    assert_eq!(inbox::crc32(&d[64..64 + 32 * n]), u(28));
    (u(12), (0..n).map(|i| (u(64 + 32 * i), u(64 + 32 * i + 8))).collect())
}

/* sums, sizes, rounding, colours */

#[test]
fn sums_are_zlibs() {
    assert_eq!(inbox::crc32(b"123456789"), 0xcbf4_3926);
    assert_eq!(inbox::adler32(b"Wikipedia"), 0x11e6_0398);
    // Adler-32 across its 5552-byte runs
    let big = vec![0xffu8; 100_000];
    let (mut a, mut b) = (1u64, 0u64);
    for &c in &big {
        a = (a + c as u64) % 65521;
        b = (b + a) % 65521;
    }
    assert_eq!(inbox::adler32(&big), (b << 16 | a) as u32);
}

#[test]
fn quick_key_is_of_both_ends() {
    let small: Vec<u8> = (0..8191u32).map(|i| i as u8).collect();
    assert_eq!(inbox::quick_key(&small), inbox::crc32(&small));
    let large: Vec<u8> = (0..20000u32).map(|i| (i * 7) as u8).collect();
    let mut ends = large[..4096].to_vec();
    ends.extend_from_slice(&large[large.len() - 4096..]);
    assert_eq!(inbox::quick_key(&large), inbox::crc32(&ends));
    // the middle isn't in it
    let mut changed = large.clone();
    changed[10000] ^= 1;
    assert_eq!(inbox::quick_key(&changed), inbox::quick_key(&large));
}

#[test]
fn sizes_as_the_firmware_fits_them() {
    use pictures::{fit, large_size, slide_fit};
    assert_eq!(fit(1600, 1600, 240, 240), (240, 240));
    assert_eq!(fit(800, 600, 200, 200), (200, 150));
    assert_eq!(fit(600, 800, 240, 240), (180, 240));
    assert_eq!(fit(1000, 3, 200, 200), (200, 1));
    assert_eq!(slide_fit(200, 150, 136), (136, 102));
    assert_eq!(slide_fit(200, 150, 99), (99, 74));
    // a pixel at least each way
    assert_eq!(slide_fit(200, 1, 136), (136, 1));
    assert_eq!(slide_fit(1, 1000, 136), (1, 136));
    // a smaller picture is left its size, a larger one fitted
    assert_eq!(large_size(100, 80, 240), (100, 80));
    assert_eq!(large_size(500, 400, 240), (240, 192));
    assert_eq!(large_size(500, 400, 176), (176, 141));
}

#[test]
fn rgb565_rounds_as_resize_c() {
    use pictures::rgb565;
    assert_eq!(rgb565(255, 255, 255), 0xffff);
    assert_eq!(rgb565(0, 0, 0), 0);
    assert_eq!(rgb565(128, 128, 128), 0x8410);
    assert_eq!(rgb565(255, 0, 0), 0xf800);
    assert_eq!(rgb565(4, 2, 4), 0x0000);
    assert_eq!(rgb565(5, 3, 5), 0x0821);
}

#[test]
fn yuv_as_jpeg_common_h() {
    use pictures::yuv_to_rgb;
    assert_eq!(yuv_to_rgb(255, 128, 128), [255, 255, 255]);
    assert_eq!(yuv_to_rgb(0, 128, 128), [0, 0, 0]);
    // JFIF's red, and values past the range cut off
    assert_eq!(yuv_to_rgb(76, 85, 255), [254, 0, 0]);
    assert_eq!(yuv_to_rgb(106, 85, 255), [255, 30, 30]);
    assert_eq!(yuv_to_rgb(46, 85, 255), [224, 0, 0]);
}

#[test]
fn luma_and_chroma_averaged_before_their_colours() {
    // rows of a saturated red's noise, past the colours' range: averaged
    // first, as the iPod's IDCT shrinks, it stays red (254, 0, 0); turned to
    // colours first it would be (240, 15, 15)
    let (w, h) = (480u32, 480u32);
    let px = (0..w * h).map(|i| if (i / w) % 2 == 0 { [106, 85, 255] } else { [46, 85, 255] }).collect();
    let src = pictures::Picture { w, h, space: pictures::Space::YCbCr, px };
    let p = pictures::parts(&src, pictures::VIDEO);
    assert_eq!((p.large.0, p.large.1), (240, 240));
    assert!(p.large.2.iter().all(|&c| c == pictures::rgb565(254, 0, 0)));
    // the frame's 2.4 rows a pixel take more of one than the other, from
    // (249, 0, 0) to (255, 5, 5): red still, where colours first would give
    // each pixel 12 or so of green (rgb565's 3)
    assert!(p.frame.2.iter().all(|&c| c >> 11 >= 30 && (c >> 5) & 63 <= 1 && c & 31 <= 1));
    // its colour red, no grey in it
    let (r, g, b) = (p.colour >> 16, p.colour >> 8 & 0xff, p.colour & 0xff);
    assert!((0xf0..=0xff).contains(&r) && g <= 4 && b <= 4, "{:08x}", p.colour);
}

#[test]
fn decoded_jpeg_keeps_luma_and_chroma_png_is_on_white() {
    let j = pictures::decode(&jpeg(64, 48, 9)).unwrap();
    assert_eq!((j.w, j.h, j.space), (64, 48, pictures::Space::YCbCr));
    let p = pictures::decode(&png(10, 10, [255, 0, 0, 128])).unwrap();
    assert_eq!(p.space, pictures::Space::Rgb);
    // half transparent red on white
    assert_eq!(p.px[0], [255, 127, 127]);
    assert!(pictures::decode(b"not a picture").is_none());
    assert!(pictures::decode(&[0xff, 0xd8, 0xff, 0xe0, 0, 2]).is_none());
}

#[test]
fn parts_at_the_screens_sizes() {
    let src = pictures::decode(&jpeg(500, 400, 1)).unwrap();
    let v = pictures::parts(&src, pictures::VIDEO);
    assert_eq!((v.large.0, v.large.1, v.large.2.len()), (240, 192, 240 * 192));
    assert_eq!((v.frame.0, v.frame.1), (200, 160));
    assert_eq!((v.slide.0, v.slide.1, v.slide.2.len()), (136, 109, 136 * 109));
    assert_eq!((v.row.0, v.row.1.len()), (36, 36 * 36));
    // the row's cover in the middle of its square, on white
    assert_eq!(v.row.1[0], 0xffff);
    assert_ne!(v.row.1[18 * 36 + 18], 0xffff);
    let p = pictures::parts(&src, pictures::PHOTO);
    assert_eq!((p.large.0, p.large.1), (176, 141));
    assert_eq!((p.frame.0, p.frame.1), (200, 160));
    assert_eq!((p.slide.0, p.slide.1), (99, 79));
    assert_eq!((p.row.0, p.row.1.len()), (32, 32 * 32));
    // smaller than the box: the large one its own size, the frame larger
    let small = pictures::decode(&jpeg(120, 90, 2)).unwrap();
    let s = pictures::parts(&small, pictures::VIDEO);
    assert_eq!((s.large.0, s.large.1, s.frame.0, s.frame.1), (120, 90, 200, 150));
}

#[test]
fn palette_colour_as_cover_palette_c() {
    // a red slide: red; a grey one: its grey, marked as grey
    let red = vec![0xf800u16; 136 * 136];
    assert_eq!(pictures::palette_colour(&red, 136, 136), 0x00ff_0000);
    let grey = vec![0x8410u16; 136 * 136];
    assert_eq!(pictures::palette_colour(&grey, 136, 136), 0x0183_8383);
    let white = vec![0xffffu16; 99 * 74];
    assert_eq!(pictures::palette_colour(&white, 74, 99), 0x01ff_ffff);
}

#[test]
fn block_layout() {
    let px = [0x1234u16, 0xabcd, 0xffff];
    let b = inbox::block(inbox::FRAME, 3, 1, &px, 0xdead_beef);
    assert_eq!(b.len(), 64);
    assert_eq!(&b[0..4], &0x5043_5752u32.to_le_bytes());
    assert_eq!(&b[4..6], &2u16.to_le_bytes());
    assert_eq!(&b[8..12], &[3, 0, 1, 0]);
    assert_eq!(&b[12..16], &inbox::crc32(&[0x34, 0x12, 0xcd, 0xab, 0xff, 0xff]).to_le_bytes());
    assert_eq!(&b[16..20], &0xdead_beefu32.to_le_bytes());
    assert!(b[20..32].iter().all(|&x| x == 0));
    assert_eq!(&b[32..38], &[0x34, 0x12, 0xcd, 0xab, 0xff, 0xff]);
}

#[test]
fn inbox_sorted_aligned_and_clashing_keys_left_out() {
    let e = |size, quick, blocks: usize| inbox::Entry {
        size,
        quick,
        crc: size ^ quick,
        adler: 1,
        blocks: vec![7u8; blocks],
        colour: 0x00ff_0000,
    };
    let built = inbox::build(vec![e(900, 5, 100), e(100, 9, 600), e(500, 1, 0), e(700, 2, 32), e(700, 2, 64)], 240, "RockWheel 1.0");
    // with blocks: two; the named one and the two of one key not counted
    assert_eq!(built.made, 2);
    let bytes = built.bytes;
    let u = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    assert_eq!((u(8), u(12), u(16), u(20), u(32)), (64, 240, 1, 3, 1));
    assert_eq!(u(24) as usize, bytes.len());
    assert_eq!(&bytes[36..49], b"RockWheel 1.0");
    let entry = |i: usize| (0..8).map(|k| u(64 + 32 * i + 4 * k)).collect::<Vec<_>>();
    // by size: the two of one key gone, a named one with no blocks
    assert_eq!(entry(0)[..2], [100, 9]);
    assert_eq!(entry(1)[..2], [500, 1]);
    assert_eq!(entry(1)[4..6], [0, 0]);
    assert_eq!(entry(2)[..2], [900, 5]);
    assert_eq!(entry(0)[4..6], [512, 600]);
    assert_eq!(entry(2)[4..6], [512 + 1024, 100]);
    assert_eq!(bytes.len(), 512 + 1024 + 512);
    assert_eq!(inbox::size_of(1024 + 512, 3), bytes.len() as u64);
}

/* the parsers' places */

#[test]
fn id3_picture_place() {
    let dir = scratch("id3");
    let pic = jpeg(40, 30, 3);
    let (song, pos) = id3_song("image/jpeg", &pic, Some("An Album"));
    let path = dir.join("a.mp3");
    fs::write(&path, &song).unwrap();
    let t = tags::read(&path).unwrap();
    let p = t.picture.unwrap();
    assert_eq!((p.kind, p.pos, p.size, p.unsync), (tags::Kind::Jpg, pos, pic.len() as u64, false));
    assert_eq!(t.album.as_deref(), Some("An Album"));
    // a MIME type matched exactly: "image/JPEG" isn't one the firmware knows
    let (song, _) = id3_song("image/JPEG", &pic, None);
    fs::write(&path, &song).unwrap();
    assert_eq!(tags::read(&path).unwrap().picture, None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn flac_picture_place() {
    let dir = scratch("flac");
    let pic = png(8, 8, [0, 0, 255, 255]);
    let mut f = b"fLaC".to_vec();
    f.extend_from_slice(&[0, 0, 0, 34]);
    let mut info = [0u8; 34];
    info[0..2].copy_from_slice(&4096u16.to_be_bytes());
    info[2..4].copy_from_slice(&4096u16.to_be_bytes());
    // 44100 Hz, 2 channels, 16 bits
    info[10..14].copy_from_slice(&[0x0a, 0xc4, 0x42, 0xf0]);
    f.extend_from_slice(&info);
    let mut block = Vec::new();
    block.extend_from_slice(&3u32.to_be_bytes());
    block.extend_from_slice(&9u32.to_be_bytes());
    block.extend_from_slice(b"image/png");
    block.extend_from_slice(&0u32.to_be_bytes());
    for v in [8u32, 8, 32, 0, pic.len() as u32] {
        block.extend_from_slice(&v.to_be_bytes());
    }
    let pos = f.len() + 4 + block.len();
    block.extend_from_slice(&pic);
    let n = block.len() as u32;
    f.extend_from_slice(&[0x80 | 6, (n >> 16) as u8, (n >> 8) as u8, n as u8]);
    f.extend_from_slice(&block);
    f.extend_from_slice(&[0xff, 0xf8, 0, 0]);
    let path = dir.join("a.flac");
    fs::write(&path, &f).unwrap();
    let p = tags::read(&path).unwrap().picture.unwrap();
    assert_eq!((p.kind, p.pos, p.size), (tags::Kind::Png, pos as u64, pic.len() as u64));
    let _ = fs::remove_dir_all(&dir);
}

/// FLAC's STREAMINFO block, 44.1 kHz
fn streaminfo(last: bool) -> Vec<u8> {
    let mut f = vec![if last { 0x80 } else { 0 }, 0, 0, 34];
    let mut info = [0u8; 34];
    info[0..2].copy_from_slice(&4096u16.to_be_bytes());
    info[2..4].copy_from_slice(&4096u16.to_be_bytes());
    info[10..14].copy_from_slice(&[0x0a, 0xc4, 0x42, 0xf0]);
    f.extend_from_slice(&info);
    f
}

/// a FLAC PICTURE block's body
fn picture_block(mime: &str, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&3u32.to_be_bytes());
    b.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    b.extend_from_slice(mime.as_bytes());
    b.extend_from_slice(&0u32.to_be_bytes());
    for v in [8u32, 8, 24, 0, data.len() as u32] {
        b.extend_from_slice(&v.to_be_bytes());
    }
    b.extend_from_slice(data);
    b
}

fn base64(d: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { A[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// a FLAC file of these blocks (kind, body) after STREAMINFO, and where each
/// body starts
fn flac_file(blocks: &[(u8, Vec<u8>)]) -> (Vec<u8>, Vec<u64>) {
    let mut f = b"fLaC".to_vec();
    f.extend_from_slice(&streaminfo(blocks.is_empty()));
    let mut at = Vec::new();
    for (i, (kind, body)) in blocks.iter().enumerate() {
        let n = body.len() as u32;
        f.extend_from_slice(&[if i + 1 == blocks.len() { 0x80 } else { 0 } | kind, (n >> 16) as u8, (n >> 8) as u8, n as u8]);
        at.push(f.len() as u64);
        f.extend_from_slice(body);
    }
    f.extend_from_slice(&[0xff, 0xf8, 0, 0]);
    (f, at)
}

/// a Vorbis comment block of these comments, and where each value starts
/// in it
fn comments(list: &[(&str, &[u8])]) -> (Vec<u8>, Vec<usize>) {
    let mut b = Vec::new();
    b.extend_from_slice(&6u32.to_le_bytes());
    b.extend_from_slice(b"vendor");
    b.extend_from_slice(&(list.len() as u32).to_le_bytes());
    let mut values = Vec::new();
    for (name, value) in list {
        b.extend_from_slice(&((name.len() + 1 + value.len()) as u32).to_le_bytes());
        b.extend_from_slice(name.as_bytes());
        b.push(b'=');
        values.push(b.len());
        b.extend_from_slice(value);
    }
    (b, values)
}

#[test]
fn flac_picture_in_its_comment_as_vorbis_c() {
    let dir = scratch("flac-comment");
    let path = dir.join("a.flac");
    let pic = noise_jpeg(40, 40, 17);
    let png_pic = png(8, 8, [1, 2, 3, 255]);
    let mbp = |mime: &str, d: &[u8]| base64(&picture_block(mime, d)).into_bytes();
    // the picture in the comment only: base64, from 4-character groups past
    // the block's header, to the comment's end
    let jpeg_value = mbp("image/jpeg", &pic);
    let (c, values) = comments(&[("ALBUM", b"Album"), ("METADATA_BLOCK_PICTURE", &jpeg_value)]);
    let (f, at) = flac_file(&[(4, c.clone())]);
    fs::write(&path, &f).unwrap();
    let t = tags::read(&path).unwrap();
    let p = t.picture.unwrap();
    let header = picture_block("image/jpeg", &[]).len();
    let start = at[0] + values[1] as u64;
    let b64 = header.div_ceil(3) as u64 * 4;
    assert_eq!((p.kind, p.base64, p.pos, p.size), (tags::Kind::Jpg, true, start + b64, jpeg_value.len() as u64 - b64));
    assert_eq!(t.album.as_deref(), Some("Album"));
    assert_eq!(tags::base64_picture_bytes(&path).unwrap(), Some(pic.clone()));
    // a PNG in the comment, then a JPEG block: the block's
    let (c, _) = comments(&[("METADATA_BLOCK_PICTURE", &mbp("image/png", &png_pic))]);
    let (f, at) = flac_file(&[(4, c), (6, picture_block("image/jpeg", &pic))]);
    fs::write(&path, &f).unwrap();
    let p = tags::read(&path).unwrap().picture.unwrap();
    assert_eq!((p.kind, p.base64, p.pos, p.size), (tags::Kind::Jpg, false, at[1] + header as u64, pic.len() as u64));
    // a PNG block first: the comment's picture isn't looked at
    let (c, _) = comments(&[("METADATA_BLOCK_PICTURE", &jpeg_value)]);
    let (f, at) = flac_file(&[(6, picture_block("image/png", &png_pic)), (4, c)]);
    fs::write(&path, &f).unwrap();
    let p = tags::read(&path).unwrap().picture.unwrap();
    assert_eq!((p.kind, p.base64, p.pos), (tags::Kind::Png, false, at[0] + picture_block("image/png", &[]).len() as u64));
    // one of a type it doesn't know, then a JPEG: the JPEG
    let (c, values) = comments(&[("METADATA_BLOCK_PICTURE", &mbp("image/gif", b"GIF89a")), ("METADATA_BLOCK_PICTURE", &jpeg_value)]);
    let (f, at) = flac_file(&[(4, c)]);
    fs::write(&path, &f).unwrap();
    let p = tags::read(&path).unwrap().picture.unwrap();
    assert_eq!((p.base64, p.pos), (true, at[0] + values[1] as u64 + b64));
    assert_eq!(tags::base64_picture_bytes(&path).unwrap(), Some(pic.clone()));
    // without STREAMINFO's frequency the file isn't taken at all
    let (c, _) = comments(&[("METADATA_BLOCK_PICTURE", &jpeg_value)]);
    let (mut f, _) = flac_file(&[(4, c)]);
    f[4 + 4 + 10..4 + 4 + 13].copy_from_slice(&[0, 0, 0]);
    fs::write(&path, &f).unwrap();
    assert_eq!(tags::read(&path).unwrap(), tags::SongTags::default());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dsf_picture_in_the_tag_its_header_points_to() {
    let dir = scratch("dsf");
    let pic = jpeg(30, 30, 18);
    let (tag, pos) = id3_song("image/jpeg", &pic, Some("DSD Album"));
    let tag = &tag[..tag.len() - 417];
    let data = 12 + 4096 * 2;
    let meta = 28 + 52 + data as u64;
    let mut f = b"DSD ".to_vec();
    f.extend_from_slice(&28u64.to_le_bytes());
    f.extend_from_slice(&(meta + tag.len() as u64).to_le_bytes());
    f.extend_from_slice(&meta.to_le_bytes());
    f.extend_from_slice(b"fmt ");
    f.extend_from_slice(&52u64.to_le_bytes());
    for v in [1u32, 0, 2, 2, 2_822_400, 1] {
        f.extend_from_slice(&v.to_le_bytes());
    }
    f.extend_from_slice(&8192u64.to_le_bytes());
    f.extend_from_slice(&4096u32.to_le_bytes());
    f.extend_from_slice(&0u32.to_le_bytes());
    f.extend_from_slice(b"data");
    f.extend_from_slice(&(data as u64).to_le_bytes());
    f.resize(f.len() + 4096 * 2, 0x69);
    f.extend_from_slice(tag);
    let path = dir.join("a.dsf");
    fs::write(&path, &f).unwrap();
    let t = tags::read(&path).unwrap();
    let p = t.picture.unwrap();
    assert_eq!((p.kind, p.pos, p.size), (tags::Kind::Jpg, meta + pos, pic.len() as u64));
    assert_eq!(t.album.as_deref(), Some("DSD Album"));
    // by its bytes, whatever its name, as dsd.c
    let other = dir.join("a.dff");
    fs::write(&other, &f).unwrap();
    assert_eq!(tags::read(&other).unwrap().picture.map(|p| p.pos), Some(meta + pos));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_ipods_own_readers_in_the_rooms_order() {
    let bmp = |depth: u16, compression: u32| {
        let mut b = vec![0u8; 54];
        b[..2].copy_from_slice(b"BM");
        b[28..30].copy_from_slice(&depth.to_le_bytes());
        b[30..34].copy_from_slice(&compression.to_le_bytes());
        b
    };
    let folder = |name: &str| Source { path: PathBuf::from(name), pos: 0, size: 0, unsync: false, base64: false, kind: None };
    let song = |kind| Source { path: PathBuf::from("s.mp3"), pos: 0, size: 0, unsync: false, base64: false, kind: Some(kind) };
    // a folder's BMP by the BMP reader, its JPEG by the JPEG one
    assert!(!ipod_cant_make(&folder("Album/cover.bmp"), &bmp(24, 0)));
    assert!(!ipod_cant_make(&folder("Album/cover.bmp"), &bmp(32, 3)));
    assert!(ipod_cant_make(&folder("Album/cover.bmp"), &bmp(8, 1)));
    assert!(!ipod_cant_make(&folder("Album/cover.jpg"), &jpeg(16, 16, 19)));
    assert!(ipod_cant_make(&folder("Album/cover.jpg"), &bmp(24, 0)));
    // a song's own only a JPEG it reads
    assert!(!ipod_cant_make(&song(tags::Kind::Jpg), &jpeg(16, 16, 19)));
    assert!(ipod_cant_make(&song(tags::Kind::Bmp), &bmp(24, 0)));
    assert!(ipod_cant_make(&song(tags::Kind::Unknown), &jpeg(16, 16, 19)));
}

/// an ASF header of one Extended Content Description object with these
/// descriptors, its object count `extra` more than it has; and where each
/// descriptor's value ends
fn asf(descriptors: &[(&str, u16, Vec<u8>)], extra: u32) -> (Vec<u8>, Vec<u64>) {
    let utf16z = |s: &str| {
        let mut v: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        v.extend_from_slice(&[0, 0]);
        v
    };
    let mut body = (descriptors.len() as u16).to_le_bytes().to_vec();
    let mut ends = Vec::new();
    for (name, vtype, value) in descriptors {
        let n = utf16z(name);
        body.extend_from_slice(&(n.len() as u16).to_le_bytes());
        body.extend_from_slice(&n);
        body.extend_from_slice(&vtype.to_le_bytes());
        body.extend_from_slice(&(value.len() as u16).to_le_bytes());
        body.extend_from_slice(value);
        ends.push((30 + 24 + body.len()) as u64);
    }
    let ext: [u8; 16] = [0x40, 0xa4, 0xd0, 0xd2, 0x07, 0xe3, 0xd2, 0x11, 0x97, 0xf0, 0x00, 0xa0, 0xc9, 0x5e, 0xa8, 0x50];
    let head: [u8; 16] = [0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c];
    let mut f = head.to_vec();
    f.extend_from_slice(&((30 + 24 + body.len()) as u64).to_le_bytes());
    f.extend_from_slice(&(1 + extra).to_le_bytes());
    f.extend_from_slice(&[1, 2]);
    f.extend_from_slice(&ext);
    f.extend_from_slice(&((24 + body.len()) as u64).to_le_bytes());
    f.extend_from_slice(&body);
    f.extend_from_slice(&[0u8; 50]);
    (f, ends)
}

fn wm_picture(mime: &str, data: &[u8]) -> Vec<u8> {
    let mut v = vec![3u8];
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    for s in [mime, ""] {
        v.extend(s.encode_utf16().flat_map(|u| u.to_le_bytes()));
        v.extend_from_slice(&[0, 0]);
    }
    v.extend_from_slice(data);
    v
}

#[test]
fn asf_picture_place_as_asf_c() {
    let dir = scratch("asf");
    let path = dir.join("a.wma");
    let pic = jpeg(16, 16, 4);
    let (f, ends) = asf(&[("WM/Picture", 1, wm_picture("image/jpeg", &pic))], 0);
    fs::write(&path, &f).unwrap();
    let p = tags::read(&path).unwrap().picture.unwrap();
    assert_eq!((p.kind, p.pos, p.size), (tags::Kind::Jpg, ends[0] - pic.len() as u64, pic.len() as u64));
    // a later one of a type it doesn't know: that type, the earlier's place
    let (f, ends) = asf(&[("WM/Picture", 1, wm_picture("image/jpeg", &pic)), ("WM/Picture", 1, wm_picture("image/gif", b"GIF89a"))], 0);
    fs::write(&path, &f).unwrap();
    let p = tags::read(&path).unwrap().picture.unwrap();
    assert_eq!((p.kind, p.pos), (tags::Kind::Unknown, ends[0] - pic.len() as u64));
    // a header whose objects don't add up has no tags at all
    let (f, _) = asf(&[("WM/Picture", 1, wm_picture("image/jpeg", &pic))], 1);
    fs::write(&path, &f).unwrap();
    assert_eq!(tags::read(&path).unwrap(), tags::SongTags::default());
    // a header and an object said to be of a terabyte, in a file of a few
    // kilobytes: only what the file has is read
    let (mut f, _) = asf(&[("WM/Picture", 1, wm_picture("image/jpeg", &pic))], 0);
    f[16..24].copy_from_slice(&(1u64 << 40).to_le_bytes());
    f[30 + 16..30 + 24].copy_from_slice(&((1u64 << 40) - 30).to_le_bytes());
    fs::write(&path, &f).unwrap();
    assert_eq!(tags::read(&path).unwrap().picture.map(|p| p.size), Some(pic.len() as u64));
    let _ = fs::remove_dir_all(&dir);
}

/* the folder's image */

#[test]
fn folder_image_in_the_searchs_order() {
    let root = scratch("folder");
    let dir = root.join("Music/Artist/Album");
    fs::create_dir_all(&dir).unwrap();
    let song = dir.join("01 Song.mp3");
    fs::write(&song, b"").unwrap();
    let find = || folder::image_for(&root, &song, Some("Al/bum"), Some("Artist"));
    assert_eq!(find(), None);
    // each found before those put here before it
    fs::write(dir.join("folder.png"), b"x").unwrap();
    assert_eq!(find(), Some(dir.join("folder.png")));
    fs::write(dir.join("cover.png"), b"x").unwrap();
    assert_eq!(find(), Some(dir.join("cover.png")));
    fs::write(dir.join("01 Song.jpg"), b"x").unwrap();
    assert_eq!(find(), Some(dir.join("01 Song.jpg")));
    fs::write(dir.parent().unwrap().join("cover.jpg"), b"x").unwrap();
    assert_eq!(find(), Some(dir.parent().unwrap().join("cover.jpg")));
    fs::create_dir_all(root.join(".rockbox/albumart")).unwrap();
    fs::write(root.join(".rockbox/albumart/Artist-Al_bum.bmp"), b"x").unwrap();
    assert_eq!(find(), Some(root.join(".rockbox/albumart/Artist-Al_bum.bmp")));
    fs::write(dir.join("folder.jpg"), b"x").unwrap();
    assert_eq!(find(), Some(dir.join("folder.jpg")));
    fs::write(dir.join("cover.bmp"), b"x").unwrap();
    assert_eq!(find(), Some(dir.join("cover.bmp")));
    fs::write(dir.join("cover.jpeg"), b"x").unwrap();
    assert_eq!(find(), Some(dir.join("cover.jpeg")));
    // the album's own name, made safe, first
    fs::write(dir.join("Al_bum.jpg"), b"x").unwrap();
    assert_eq!(find(), Some(dir.join("Al_bum.jpg")));
    let _ = fs::remove_dir_all(&root);
}

/* runs */

#[test]
fn run_refuses_a_disk_that_isnt_rockwheels() {
    let none = scratch("not-rockwheel");
    assert!(matches!(run(&none, &opts(u64::MAX / 4), &no_stop()), Err(Error::NoRockWheel)));
    let old = ipod("old-firmware", "ipodvideo", "albumart:lcd_color");
    assert!(matches!(run(&old, &opts(u64::MAX / 4), &no_stop()), Err(Error::Older)));
    let other = ipod("other-ipod", "ipod6g", FEATURES);
    assert!(matches!(run(&other, &opts(u64::MAX / 4), &no_stop()), Err(Error::OtherModel(_))));
    for d in [none, old, other] {
        assert!(!d.join(".rockbox").join(inbox::INBOX).exists());
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn run_writes_the_inbox_with_the_start_of_reading_for_its_time() {
    let root = ipod("run", "ipodvideo", FEATURES);
    let dir = root.join("Music/A");
    fs::create_dir_all(&dir).unwrap();
    let pic = jpeg(300, 300, 5);
    let (song, _) = id3_song("image/jpeg", &pic, Some("A"));
    fs::write(dir.join("1.mp3"), &song).unwrap();
    // the same picture again: made once
    fs::write(dir.join("2.mp3"), &song).unwrap();
    // a song in Finder's folder, macOS's AppleDouble file beside a song and
    // one in its Trash aren't read
    let other = id3_song("image/jpeg", &jpeg(50, 50, 6), None).0;
    fs::create_dir_all(root.join("iPod_Control/Music/F00")).unwrap();
    fs::write(root.join("iPod_Control/Music/F00/x.mp3"), &other).unwrap();
    fs::write(dir.join("._1.mp3"), &other).unwrap();
    fs::create_dir_all(root.join(".Trashes/501")).unwrap();
    fs::write(root.join(".Trashes/501/x.mp3"), &other).unwrap();
    // a stale .tmp of a write cut short
    fs::write(root.join(".rockbox").join(inbox::INBOX_TMP), b"cut short").unwrap();
    let before = SystemTime::now();
    let r = run(&root, &opts(u64::MAX / 4), &no_stop()).unwrap();
    assert_eq!((r.model.as_str(), r.songs, r.with_picture, r.pictures, r.made, r.written), ("ipodvideo", 2, 2, 1, 1, true));
    let file = root.join(".rockbox").join(inbox::INBOX);
    let (side, entries) = inbox_entries(&file);
    assert_eq!((side, entries), (240, vec![(pic.len() as u32, inbox::crc32(&pic))]));
    assert!(!root.join(".rockbox").join(inbox::INBOX_TMP).exists());
    // its time 2 s before the reading began, FAT's step
    let t = fs::metadata(&file).unwrap().modified().unwrap();
    let want = before - Duration::from_secs(2);
    let off = t.duration_since(want).unwrap_or_else(|e| e.duration());
    assert!(off < Duration::from_millis(1500), "{t:?} vs {want:?}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn run_with_no_room_writes_nothing() {
    let root = ipod("no-room", "ipodcolor", FEATURES);
    let (song, _) = id3_song("image/jpeg", &jpeg(200, 200, 8), None);
    fs::write(root.join("s.mp3"), &song).unwrap();
    let r = run(&root, &opts(10 * 1024 * 1024), &no_stop()).unwrap();
    assert_eq!((r.model.as_str(), r.made, r.left_out, r.written), ("ipodcolor", 0, 1, false));
    assert_eq!(r.none_because.as_deref(), Some("no room on the iPod"));
    assert!(!root.join(".rockbox").join(inbox::INBOX).exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn run_short_of_room_makes_what_the_ipod_cant_read_first() {
    let root = ipod("d2", "ipodvideo", FEATURES);
    let readable = jpeg(240, 240, 9);
    let unreadable = png(240, 240, [10, 200, 30, 255]);
    fs::write(root.join("a.mp3"), id3_song("image/jpeg", &readable, None).0).unwrap();
    fs::write(root.join("b.mp3"), id3_song("image/png", &unreadable, None).0).unwrap();
    let all = run(&root, &Options { dry_run: true, ..opts(u64::MAX / 4) }, &no_stop()).unwrap();
    assert_eq!((all.made, all.ipod_unreadable, all.written), (2, 1, false));
    // room for one picture's blocks and what the iPod writes of it
    let one = (all.inbox_bytes - inbox::size_of(0, 2)) / 2;
    let free = floor_bytes(2) + inbox::size_of(one as usize, 1) + ipod_bytes(pictures::VIDEO) + 1000;
    let r = run(&root, &opts(free), &no_stop()).unwrap();
    assert_eq!((r.made, r.left_out, r.written), (1, 1, true));
    let (_, entries) = inbox_entries(&root.join(".rockbox").join(inbox::INBOX));
    assert_eq!(entries, vec![(unreadable.len() as u32, inbox::crc32(&unreadable))]);
    let _ = fs::remove_dir_all(&root);
}

/// covers_songs.dat version 2 with one song whose picture these bytes are,
/// in slot 1, bound to covers.dat's sum `covers`
fn songs_file(pic: &[u8], covers: u32) -> Vec<u8> {
    let mut d = vec![0u8; 56 + 48 + 16 + 16];
    let put = |d: &mut Vec<u8>, o: usize, v: u32| d[o..o + 4].copy_from_slice(&v.to_le_bytes());
    put(&mut d, 0, 0x5343_4252);
    put(&mut d, 4, 2);
    put(&mut d, 8, 1);
    put(&mut d, 12, 1);
    put(&mut d, 16, 1);
    put(&mut d, 20, covers);
    put(&mut d, 56 + 20, pic.len() as u32);
    put(&mut d, 56 + 28, inbox::crc32(pic));
    put(&mut d, 56 + 32, inbox::adler32(pic));
    put(&mut d, 56 + 36, 1);
    let sum = index_hash(&d[56..104], FNV_SEED);
    put(&mut d, 24, sum);
    // the pictures' part: slot 1
    d[56 + 48 + 16] = 1;
    d
}

#[test]
fn run_names_what_the_ipod_has_without_sending_it() {
    let root = ipod("known", "ipodvideo", FEATURES);
    let pic = jpeg(100, 100, 10);
    fs::write(root.join("s.mp3"), id3_song("image/jpeg", &pic, None).0).unwrap();
    fs::write(root.join(".rockbox/covers_songs.dat"), songs_file(&pic, 0)).unwrap();
    let r = run(&root, &opts(u64::MAX / 4), &no_stop()).unwrap();
    assert_eq!((r.known, r.made, r.written), (1, 0, false));
    assert_eq!(r.none_because.as_deref(), Some("no picture to make"));
    // covers.dat isn't the one the file was written with: the iPod makes its
    // pictures again, so this one is sent
    let mut covers = vec![0u8; 64];
    covers[0..4].copy_from_slice(&0x5643_4252u32.to_le_bytes());
    covers[4..8].copy_from_slice(&3u32.to_le_bytes());
    covers[8..12].copy_from_slice(&1u32.to_le_bytes());
    covers[40] = 7;
    fs::write(root.join(".rockbox/covers.dat"), &covers).unwrap();
    assert_ne!(covers_sum(&root), 0);
    let r = run(&root, &opts(u64::MAX / 4), &no_stop()).unwrap();
    assert_eq!((r.known, r.made, r.written), (0, 1, true));
    // with it bound to that covers.dat, known again
    fs::write(root.join(".rockbox/covers_songs.dat"), songs_file(&pic, covers_sum(&root))).unwrap();
    assert_eq!(ipod_has(&root).len(), 1);
    // its songs' part damaged: none known
    let mut bad = songs_file(&pic, covers_sum(&root));
    bad[56 + 4] ^= 1;
    fs::write(root.join(".rockbox/covers_songs.dat"), &bad).unwrap();
    assert!(ipod_has(&root).is_empty());
    let _ = fs::remove_dir_all(&root);
}

/// a JPEG of `len` bytes or more, its middle a run of bytes that a decoder
/// skips (a COM segment), so that changing one there changes no pixel and
/// no end
fn jpeg_with_middle(w: u32, h: u32, seed: u8, middle: usize) -> Vec<u8> {
    let j = jpeg(w, h, seed);
    let mut out = j[..2].to_vec();
    let com = vec![b'x'; middle];
    out.extend_from_slice(&[0xff, 0xfe]);
    out.extend_from_slice(&((com.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&com);
    out.extend_from_slice(&j[2..]);
    out
}

#[test]
fn run_leaves_out_every_picture_whose_quick_key_another_has() {
    // the reviewer's vol-clash: two pictures differing in one middle byte,
    // with room for one; and a third of its own
    let root = ipod("clash", "ipodvideo", FEATURES);
    let a = jpeg_with_middle(200, 200, 14, 20000);
    let mut b = a.clone();
    b[a.len() / 2] ^= 0x55;
    assert_eq!((a.len(), inbox::quick_key(&a)), (b.len(), inbox::quick_key(&b)));
    assert_ne!(inbox::crc32(&a), inbox::crc32(&b));
    fs::write(root.join("a.mp3"), id3_song("image/jpeg", &a, None).0).unwrap();
    fs::write(root.join("b.mp3"), id3_song("image/jpeg", &b, None).0).unwrap();
    // room for one picture only: neither is made, the room isn't theirs
    let one = inbox::size_of(240 * 240 * 2 + 200 * 200 * 2 + 136 * 136 * 2 + 32 * 32 * 2 + 4096, 1);
    let free = floor_bytes(2) + one + ipod_bytes(pictures::VIDEO);
    let r = run(&root, &opts(free), &no_stop()).unwrap();
    assert_eq!((r.pictures, r.clashing, r.made, r.left_out, r.written), (2, 2, 0, 0, false));
    assert_eq!(r.none_because.as_deref(), Some("no picture to make"));
    // with room for all, still neither, and no file of no entries (F-A3)
    let r = run(&root, &opts(u64::MAX / 4), &no_stop()).unwrap();
    assert_eq!((r.clashing, r.made, r.written), (2, 0, false));
    assert!(!root.join(".rockbox").join(inbox::INBOX).exists());
    // a third picture: it alone goes
    let c = jpeg(120, 120, 15);
    fs::write(root.join("c.mp3"), id3_song("image/jpeg", &c, None).0).unwrap();
    let r = run(&root, &opts(free), &no_stop()).unwrap();
    assert_eq!((r.clashing, r.made, r.left_out, r.written), (2, 1, 0, true));
    let (_, entries) = inbox_entries(&root.join(".rockbox").join(inbox::INBOX));
    assert_eq!(entries, vec![(c.len() as u32, inbox::crc32(&c))]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unsynchronised_picture_read_to_its_size_decoded() {
    // the reviewer's vol-unsync: a whole tag unsynchronised (ID3v2.3, header
    // flag 0x80), its picture full of 0xff bytes
    let dir = scratch("unsync");
    let pic = noise_jpeg(300, 300, 16);
    assert!(pic.iter().filter(|&&c| c == 0xff).count() > 100);
    let mut frames = Vec::new();
    id3_frame(&mut frames, b"TALB", b"\0Unsync");
    let mut apic = b"\0image/jpeg\0\x03\0".to_vec();
    apic.extend_from_slice(&pic);
    id3_frame(&mut frames, b"APIC", &apic);
    let mut stuffed = Vec::new();
    for (i, &c) in frames.iter().enumerate() {
        stuffed.push(c);
        if c == 0xff && (i + 1 == frames.len() || frames[i + 1] == 0 || frames[i + 1] >= 0xe0) {
            stuffed.push(0);
        }
    }
    let n = stuffed.len() as u32;
    let mut f = b"ID3\x03\x00\x80".to_vec();
    f.extend_from_slice(&[(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]);
    f.extend_from_slice(&stuffed);
    f.extend_from_slice(&[0xff, 0xfb, 0x90, 0x64]);
    f.resize(f.len() + 413, 0);
    let path = dir.join("u.mp3");
    fs::write(&path, &f).unwrap();
    let p = tags::read(&path).unwrap().picture.unwrap();
    assert!(p.unsync);
    assert_eq!(p.size, pic.len() as u64);
    let src = Source { path: path.clone(), pos: p.pos, size: p.size, unsync: true, base64: false, kind: Some(p.kind) };
    let (raw, decoded) = src.read().unwrap();
    // the sums over the raw bytes, as the iPod sums them; the picture whole
    assert_eq!(raw, f[p.pos as usize..(p.pos + p.size) as usize]);
    // the raw range has stuffed bytes in it, so it alone decodes short
    assert!(raw.windows(2).any(|w| w == [0xff, 0]));
    assert_eq!(decoded, pic);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_takes_a_folder_image_for_a_picture_that_cant_be_decoded() {
    let root = ipod("fallback", "ipodvideo", FEATURES);
    let dir = root.join("Music/B");
    fs::create_dir_all(&dir).unwrap();
    // a JPEG's start and nothing else: neither the iPod nor this decodes it
    let broken = [0xffu8, 0xd8, 0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0];
    fs::write(dir.join("s.mp3"), id3_song("image/jpeg", &broken, None).0).unwrap();
    let image = jpeg(120, 120, 11);
    fs::write(dir.join("cover.jpg"), &image).unwrap();
    let r = run(&root, &opts(u64::MAX / 4), &no_stop()).unwrap();
    assert_eq!((r.undecodable, r.made, r.written), (1, 1, true));
    let (_, entries) = inbox_entries(&root.join(".rockbox").join(inbox::INBOX));
    assert_eq!(entries, vec![(image.len() as u32, inbox::crc32(&image))]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn run_tells_how_far_it_is_and_a_stop_on_the_way_writes_nothing() {
    let root = ipod("progress", "ipodvideo", FEATURES);
    for (i, seed) in [20u8, 21, 22].iter().enumerate() {
        fs::write(root.join(format!("{i}.mp3")), id3_song("image/jpeg", &jpeg(60, 60, *seed), None).0).unwrap();
    }
    let mut seen = Vec::new();
    let r = run_with(&root, &opts(u64::MAX / 4), &no_stop(), &mut |p| seen.push(p)).unwrap();
    assert!(r.written);
    assert_eq!(seen.first(), Some(&Progress::Reading { done: 0, total: 0 }));
    assert!(seen.contains(&Progress::Making { done: 2, total: 3 }));
    // the count is of those made: it ends at all of them
    assert!(seen.contains(&Progress::Making { done: 3, total: 3 }));
    assert!(seen.contains(&Progress::Reading { done: 3, total: 3 }));
    assert_eq!(seen.last(), Some(&Progress::Writing));
    // stopped while it makes them: nothing written, an older file kept
    fs::write(root.join(".rockbox").join(inbox::INBOX), b"older").unwrap();
    let stop = AtomicBool::new(false);
    let r = run_with(&root, &opts(u64::MAX / 4), &stop, &mut |p| {
        if matches!(p, Progress::Making { done: 1, .. }) {
            stop.store(true, Ordering::Relaxed);
        }
    });
    assert!(matches!(r, Err(Error::Stopped)));
    assert_eq!(fs::read(root.join(".rockbox").join(inbox::INBOX)).unwrap(), b"older");
    assert!(!root.join(".rockbox").join(inbox::INBOX_TMP).exists());
    let _ = fs::remove_dir_all(&root);
}

/// Review of part B, X2/X3: an iPod gone or refused is an iPod that can't be
/// read, not songs without pictures
#[test]
fn run_tells_an_ipod_it_cant_read_from_one_without_pictures() {
    // every song gone after the walk, as an iPod unplugged then
    let root = ipod("gone-songs", "ipodvideo", FEATURES);
    for i in 0..3u8 {
        fs::write(root.join(format!("{i}.mp3")), id3_song("image/jpeg", &jpeg(40, 40, 30 + i), None).0).unwrap();
    }
    let r = run_with(&root, &opts(u64::MAX / 4), &no_stop(), &mut |p| {
        if p == (Progress::Reading { done: 0, total: 3 }) {
            for i in 0..3 {
                let _ = fs::remove_file(root.join(format!("{i}.mp3")));
            }
        }
    });
    assert!(matches!(r, Err(Error::Read(_))), "{r:?}");
    // the volume gone (its .rockbox) while the songs were read
    for i in 0..3u8 {
        fs::write(root.join(format!("{i}.mp3")), id3_song("image/jpeg", &jpeg(40, 40, 30 + i), None).0).unwrap();
    }
    let r = run_with(&root, &opts(u64::MAX / 4), &no_stop(), &mut |p| {
        if p == (Progress::Reading { done: 0, total: 3 }) {
            let _ = fs::rename(root.join(".rockbox"), root.join("rockbox-moved"));
        }
    });
    assert!(matches!(r, Err(Error::Read(_))), "{r:?}");
    fs::rename(root.join("rockbox-moved"), root.join(".rockbox")).unwrap();
    // refused, as macOS's privacy settings refuse a volume: a permission
    // error, not "no RockWheel"
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let rb = root.join(".rockbox");
        fs::set_permissions(&rb, fs::Permissions::from_mode(0o000)).unwrap();
        let r = run(&root, &opts(u64::MAX / 4), &no_stop());
        fs::set_permissions(&rb, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(&r, Err(Error::Read(e)) if e.kind() == std::io::ErrorKind::PermissionDenied), "{r:?}");
    }
    // and with all that back, it works
    assert!(run(&root, &opts(u64::MAX / 4), &no_stop()).unwrap().written);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn run_stops_when_asked() {
    let root = ipod("stop", "ipodvideo", FEATURES);
    fs::write(root.join("s.mp3"), id3_song("image/jpeg", &jpeg(50, 50, 12), None).0).unwrap();
    let stop = AtomicBool::new(true);
    assert!(matches!(run(&root, &opts(u64::MAX / 4), &stop), Err(Error::Stopped)));
    assert!(!root.join(".rockbox").join(inbox::INBOX).exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn songs_as_the_scan_finds_them() {
    let root = scratch("ignore");
    // names with a dot first that aren't macOS's own are songs and folders
    // like any (pathfuncs.c macos_dot_name())
    for d in ["A", "B", "B/C", ".hidden", "...Baby One More Time", ".Trash-1000", ".Spotlight-V100", ".rockbox", "iPod_Control/Music"] {
        fs::create_dir_all(root.join(d)).unwrap();
        fs::write(root.join(d).join("s.mp3"), b"").unwrap();
    }
    fs::write(root.join("B/database.ignore"), b"").unwrap();
    fs::write(root.join("B/C/database.unignore"), b"").unwrap();
    fs::write(root.join("A/notes.txt"), b"").unwrap();
    fs::write(root.join("A/._s.mp3"), b"").unwrap();
    fs::write(root.join("A/.DS_Store"), b"").unwrap();
    fs::write(root.join("A/.early.mp3"), b"").unwrap();
    let list = songs(&root, &no_stop()).unwrap();
    let mut want = vec![
        root.join("...Baby One More Time/s.mp3"),
        root.join(".hidden/s.mp3"),
        root.join("A/.early.mp3"),
        root.join("A/s.mp3"),
        root.join("B/C/s.mp3"),
    ];
    want.sort();
    assert_eq!(list, want);
    assert!(macos_name("._x") && macos_name(".DS_Store") && macos_name(".trashes") && macos_name(".Trash-1000"));
    assert!(!macos_name(".DS_Stores") && !macos_name("...Baby") && !macos_name(".hidden") && !macos_name("x"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ipod_unreadable_kinds() {
    let baseline = jpeg(16, 16, 13);
    assert!(!ipod_unreadable(&baseline));
    let mut progressive = baseline.clone();
    let sof = progressive.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    progressive[sof + 1] = 0xc2;
    assert!(ipod_unreadable(&progressive));
    assert!(ipod_unreadable(&png(4, 4, [0, 0, 0, 255])));
    assert!(ipod_unreadable(b"BM"));
}
