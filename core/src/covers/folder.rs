//! A song's folder image, as the firmware chooses it: apps/recorder/albumart.c
//! search_albumart_files() with ":" (the track's own image last), then
//! pictureflow's folder_png(), cover.png or folder.png beside it, which the
//! search passes over.

use std::path::{Path, PathBuf};

const EXTS: [&str; 3] = ["jpeg", "jpg", "bmp"];

/// fix_path_part(): a name made safe for a file name
fn safe(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '"' => '\'',
            '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|' => '_',
            c => c,
        })
        .collect()
}

fn try_exts(stem: &Path) -> Option<PathBuf> {
    for e in EXTS {
        let mut p = stem.as_os_str().to_owned();
        p.push(".");
        p.push(e);
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// The image the search finds for a song at `song` (under the volume's
/// `root`), with its album and its album artist, else its artist; then a PNG
/// beside it if the search finds none
pub fn image_for(root: &Path, song: &Path, album: Option<&str>, artist: Option<&str>) -> Option<PathBuf> {
    let dir = song.parent()?;
    let album = album.filter(|a| !a.is_empty());
    let found = (|| {
        if let Some(a) = album {
            if let Some(p) = try_exts(&dir.join(safe(a))) {
                return Some(p);
            }
        }
        if let Some(p) = try_exts(&dir.join("cover")) {
            return Some(p);
        }
        let folder = dir.join("folder.jpg");
        if folder.is_file() {
            return Some(folder);
        }
        if let (Some(ar), Some(a)) = (artist, album) {
            let name = safe(&format!("{ar}-{a}"));
            if let Some(p) = try_exts(&root.join(".rockbox").join("albumart").join(name)) {
                return Some(p);
            }
        }
        // the parent folder, if the song isn't at the volume's top
        if dir != root {
            if let Some(parent) = dir.parent() {
                if let Some(a) = album {
                    if let Some(p) = try_exts(&parent.join(safe(a))) {
                        return Some(p);
                    }
                }
                if let Some(p) = try_exts(&parent.join("cover")) {
                    return Some(p);
                }
            }
        }
        // the track's own, last
        try_exts(&song.with_extension(""))
    })();
    found.or_else(|| ["cover.png", "folder.png"].iter().map(|n| dir.join(n)).find(|p| p.is_file()))
}
