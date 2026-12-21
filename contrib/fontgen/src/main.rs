//! Rasterize the characters notifications use into a compact alpha atlas.
//!
//! Format (little endian), read by `crates/veryon/src/notify/font.rs`:
//!
//! ```text
//! "VFN1"  u8 face count
//! face:   u8 pixel size, u8 ascent, u8 line height, u16 glyph count
//! glyph:  u32 code point, u16 advance (1/64 px), i8 x min, i8 y min,
//!         u8 width, u8 height, u32 offset into the coverage data
//! u32 coverage length, then one byte of coverage per pixel
//! ```

use std::{env, fs};

/// Face 0 is the body text, 1 the medium label (the clock, buttons), 2 the
/// large display (the big clock), and the last one the title. Fonts: 0
/// regular, 1 medium, 2 semibold.
const FACES: [(usize, f32); 4] = [(0, 14.0), (1, 14.0), (2, 22.0), (2, 14.0)];

/// `--big`: the desktop widgets' atlas (`widget-font.bin`). Face 0 the big
/// clock (light digits at 64 px, only what a time and a date need), face 1
/// the values (medium, 30 px, every character).
const BIG_FACES: [(usize, f32, bool); 2] = [(0, 64.0, true), (1, 30.0, false)];

fn clock_characters() -> Vec<char> {
    "0123456789:./-– %°".chars().collect()
}

fn characters() -> Vec<char> {
    let mut chars: Vec<char> = (0x20u32..=0x7e).chain(0xa0..=0xff).filter_map(char::from_u32).collect();
    chars.extend(['\u{2013}', '\u{2014}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2026}', '\u{2190}', '\u{2191}', '\u{2192}', '\u{2193}', '\u{00b7}']);
    chars.sort_unstable();
    chars.dedup();
    chars
}

fn main() {
    let mut args: Vec<String> = env::args().collect();
    let big = args.iter().any(|arg| arg == "--big");
    args.retain(|arg| arg != "--big");
    let [_, regular, medium, semibold, out] = args.as_slice() else {
        eprintln!("usage: veryon-fontgen [--big] <regular.ttf> <medium.ttf> <semibold.ttf> <out.bin>");
        std::process::exit(2);
    };
    let faces: Vec<(usize, f32, bool)> = if big {
        BIG_FACES.to_vec()
    } else {
        FACES.iter().map(|(font, size)| (*font, *size, false)).collect()
    };
    let fonts = [regular, medium, semibold].map(|path| {
        let data = fs::read(path).expect("read font");
        fontdue::Font::from_bytes(data, fontdue::FontSettings::default()).expect("parse font")
    });
    let mut header = b"VFN1".to_vec();
    header.push(faces.len() as u8);
    let mut coverage = Vec::new();
    for (font_index, size, clock) in faces {
        let font = &fonts[font_index];
        let lines = font.horizontal_line_metrics(size).expect("line metrics");
        let wanted = if clock { clock_characters() } else { characters() };
        let chars: Vec<char> = wanted.into_iter().filter(|c| font.has_glyph(*c)).collect();
        header.push(size as u8);
        header.push(lines.ascent.ceil() as u8);
        header.push(lines.new_line_size.ceil() as u8);
        header.extend((chars.len() as u16).to_le_bytes());
        for c in chars {
            let (metrics, bitmap) = font.rasterize(c, size);
            header.extend((c as u32).to_le_bytes());
            header.extend(((metrics.advance_width * 64.0).round() as u16).to_le_bytes());
            header.push(metrics.xmin as i8 as u8);
            header.push(metrics.ymin as i8 as u8);
            header.push(metrics.width as u8);
            header.push(metrics.height as u8);
            header.extend((coverage.len() as u32).to_le_bytes());
            coverage.extend(bitmap);
        }
    }
    header.extend((coverage.len() as u32).to_le_bytes());
    header.extend(coverage);
    fs::write(out, &header).expect("write atlas");
    eprintln!("wrote {} bytes to {out}", header.len());
}
