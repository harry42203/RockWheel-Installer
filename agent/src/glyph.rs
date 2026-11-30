//! The helper's icon: a click wheel, drawn here at the size each system
//! wants, so no picture file goes with the helper.
//!
//! - [`wheel`]: black on clear, for the Mac's menu bar, which draws it in
//!   the bar's own colour (a template image).
//! - [`wheel_outlined`]: light grey with a dark edge, for a Linux panel,
//!   which shows the picture as it is: the wheel stands out on light and
//!   dark panels alike.

/// Samples per pixel along each axis, for smooth edges
const SAMPLES: u32 = 4;

/// How many of the pixel's samples at (x, y) fall inside the wheel (its ring
/// and centre button) grown by `grow` pixels all round, of `SAMPLES²`
fn hits(size: u32, x: u32, y: u32, grow: f64) -> u32 {
    let s = size as f64;
    let (c, outer, inner, button) = (s / 2.0, s * 0.44, s * 0.22, s * 0.12);
    let mut hits = 0;
    for sy in 0..SAMPLES {
        for sx in 0..SAMPLES {
            let px = x as f64 + (sx as f64 + 0.5) / SAMPLES as f64 - c;
            let py = y as f64 + (sy as f64 + 0.5) / SAMPLES as f64 - c;
            let r = (px * px + py * py).sqrt();
            if (r <= outer + grow && r >= inner - grow) || r <= button + grow {
                hits += 1;
            }
        }
    }
    hits
}

/// The share of the pixel inside the grown wheel, 0.0 to 1.0
fn coverage(size: u32, x: u32, y: u32, grow: f64) -> f64 {
    hits(size, x, y, grow) as f64 / (SAMPLES * SAMPLES) as f64
}

/// RGBA, `size` × `size`, black on clear. 36 pixels for the Mac's menu
/// bar's 18 points on a Retina screen.
pub fn wheel(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            rgba[i + 3] = (hits(size, x, y, 0.0) * 255 / (SAMPLES * SAMPLES)) as u8;
        }
    }
    rgba
}

/// The wheel's fill, light grey
const FILL: f64 = 235.0;
/// Its edge, dark grey, and how opaque the edge is
const EDGE: f64 = 40.0;
const EDGE_ALPHA: f64 = 0.75;
/// How wide the edge is, as a share of the icon: about a pixel at the
/// panels' usual 22 to 32
const EDGE_WIDTH: f64 = 0.04;

/// RGBA, `size` × `size`: the wheel light grey with a dark edge round it
pub fn wheel_outlined(size: u32) -> Vec<u8> {
    let grow = (size as f64 * EDGE_WIDTH).max(1.0);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let fill = coverage(size, x, y, 0.0);
            let edge = (coverage(size, x, y, grow) - fill).max(0.0) * EDGE_ALPHA;
            let alpha = fill + edge;
            let i = ((y * size + x) * 4) as usize;
            if alpha > 0.0 {
                let grey = ((FILL * fill + EDGE * edge) / alpha).round() as u8;
                rgba[i..i + 3].fill(grey);
                rgba[i + 3] = (alpha * 255.0).round() as u8;
            }
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    /// The ring and the button are solid, the gap between them and the
    /// corners clear, and the pixels black: the Mac colours them itself
    #[test]
    fn the_template_wheel() {
        let n = 36;
        let w = wheel(n);
        assert_eq!(w.len(), (n * n * 4) as usize);
        assert_eq!(at(&w, n, 18, 18), [0, 0, 0, 255]); // the button
        assert_eq!(at(&w, n, 18, 18 - 12)[3], 255); // the ring
        assert_eq!(at(&w, n, 18, 18 - 6)[3], 0); // between them
        assert_eq!(at(&w, n, 0, 0)[3], 0); // a corner
        assert!(w.chunks(4).all(|p| p[..3] == [0, 0, 0]));
    }

    /// Light inside, dark round the outside of the ring and in its gap,
    /// clear in the corners, at every size a panel asks for
    #[test]
    fn the_outlined_wheel() {
        for n in [16, 22, 24, 32, 48] {
            let w = wheel_outlined(n);
            assert_eq!(w.len(), (n * n * 4) as usize);
            let c = n / 2;
            let button = at(&w, n, c, c);
            assert!(button[3] == 255 && button[0] > 200, "{n}: {button:?}");
            assert_eq!(at(&w, n, 0, 0)[3], 0, "{n}");
            // some edge pixels: dark and partly see-through
            assert!(w.chunks(4).any(|p| p[3] > 64 && p[0] < 100), "{n}");
            // grey: the same in red, green and blue
            assert!(w.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2]), "{n}");
        }
    }
}
