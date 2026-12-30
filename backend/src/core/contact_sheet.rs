//! One picture that shows a whole batch (KT-2757), so that twelve results are read
//! at a glance instead of being opened one by one.

use anyhow::{Context, Result};
use image::{imageops, Rgb, RgbImage};

/// Side of one picture on the sheet.
const CELL: u32 = 320;
const GAP: u32 = 10;
/// Strip above each picture that holds its number.
const LABEL: u32 = 26;
const PAPER: Rgb<u8> = Rgb([32, 34, 38]);
const EMPTY: Rgb<u8> = Rgb([58, 61, 67]);
const INK: Rgb<u8> = Rgb([235, 236, 238]);

/// 3 × 5 digits, one row per entry: no font to ship for ten characters.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// One place on the sheet.
pub struct Cell {
    /// The number of the job in its batch, from 1.
    pub number: u32,
    /// The file of the picture; none leaves an empty place, so that the others keep
    /// theirs.
    pub path: Option<String>,
    /// A texture is shown repeated, 2 × 2: a seam only shows that way.
    pub repeat: bool,
}

/// Draws the sheet, as a JPEG. A picture that cannot be read leaves its place empty.
pub fn draw(cells: &[Cell]) -> Result<Vec<u8>> {
    anyhow::ensure!(!cells.is_empty(), "nothing to draw");
    let columns = (1..).find(|n| n * n >= cells.len()).unwrap_or(1) as u32;
    let rows = (cells.len() as u32).div_ceil(columns);
    let (step_x, step_y) = (CELL + GAP, CELL + LABEL + GAP);
    let mut sheet = RgbImage::from_pixel(columns * step_x + GAP, rows * step_y + GAP, PAPER);
    for (position, cell) in cells.iter().enumerate() {
        let position = position as u32;
        let x = GAP + (position % columns) * step_x;
        let y = GAP + (position / columns) * step_y;
        write_number(&mut sheet, x, y, cell.number);
        let y = y + LABEL;
        match cell.path.as_deref().map(|path| picture(path, cell.repeat)) {
            Some(Ok(drawn)) => {
                let left = x + (CELL - drawn.width()) / 2;
                let top = y + (CELL - drawn.height()) / 2;
                imageops::replace(&mut sheet, &drawn, left.into(), top.into());
            }
            other => {
                if let Some(Err(error)) = other {
                    tracing::warn!("a picture is missing from its contact sheet: {error}");
                }
                imageops::replace(
                    &mut sheet,
                    &RgbImage::from_pixel(CELL, CELL, EMPTY),
                    x.into(),
                    y.into(),
                );
            }
        }
    }
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88).encode_image(&sheet)?;
    Ok(bytes)
}

fn picture(path: &str, repeat: bool) -> Result<RgbImage> {
    let decoded = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()
        .with_context(|| format!("cannot read {path}"))?;
    let side = if repeat { CELL / 2 } else { CELL };
    let small = decoded.thumbnail(side, side).to_rgba8();
    // A transparent picture is shown on the grey of an empty place.
    let mut flat = RgbImage::from_pixel(small.width(), small.height(), EMPTY);
    for (x, y, pixel) in small.enumerate_pixels() {
        let alpha = u16::from(pixel[3]);
        let under = flat.get_pixel_mut(x, y);
        for channel in 0..3 {
            let mixed =
                u16::from(pixel[channel]) * alpha + u16::from(under[channel]) * (255 - alpha);
            under[channel] = (mixed / 255) as u8;
        }
    }
    if !repeat {
        return Ok(flat);
    }
    let (width, height) = flat.dimensions();
    Ok(RgbImage::from_fn(width * 2, height * 2, |x, y| {
        *flat.get_pixel(x % width, y % height)
    }))
}

fn write_number(sheet: &mut RgbImage, x: u32, y: u32, number: u32) {
    const DOT: u32 = 4;
    for (at, digit) in number.to_string().bytes().enumerate() {
        let left = x + at as u32 * 4 * DOT;
        for (row, bits) in DIGITS[usize::from(digit - b'0')].iter().enumerate() {
            for column in 0..3 {
                if bits & (0b100 >> column) == 0 {
                    continue;
                }
                for (dx, dy) in (0..DOT).flat_map(|dx| (0..DOT).map(move |dy| (dx, dy))) {
                    sheet.put_pixel(left + column * DOT + dx, y + row as u32 * DOT + dy, INK);
                }
            }
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn file(dir: &std::path::Path, name: &str, pixels: RgbImage) -> Option<String> {
        let path = dir.join(name);
        pixels.save(&path).unwrap();
        Some(path.display().to_string())
    }

    /// Whether a drawn pixel is near this colour: JPEG moves it a little.
    fn near(drawn: &Rgb<u8>, asked: [u8; 3]) -> bool {
        (0..3).all(|at| drawn[at].abs_diff(asked[at]) < 24)
    }

    #[test]
    fn every_result_keeps_its_place_and_a_texture_is_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let red = file(
            dir.path(),
            "red.png",
            RgbImage::from_pixel(64, 64, Rgb([220, 20, 20])),
        );
        // Left half blue, right half yellow: repeated, the colours alternate twice.
        let halves = file(
            dir.path(),
            "halves.png",
            RgbImage::from_fn(640, 640, |x, _| {
                if x < 320 {
                    Rgb([20, 20, 220])
                } else {
                    Rgb([220, 220, 20])
                }
            }),
        );
        let cell = |number, path, repeat| Cell {
            number,
            path,
            repeat,
        };
        let bytes = draw(&[
            cell(1, red, false),
            cell(2, None, false),
            cell(3, halves, true),
            cell(4, Some("/nowhere.png".into()), false),
        ])
        .unwrap();
        let sheet = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(sheet.width(), 2 * (CELL + GAP) + GAP);
        assert_eq!(sheet.height(), 2 * (CELL + LABEL + GAP) + GAP);

        let middle = |column: u32, row: u32, across: u32| {
            *sheet.get_pixel(
                GAP + column * (CELL + GAP) + across,
                GAP + LABEL + row * (CELL + LABEL + GAP) + CELL / 2 + 5,
            )
        };
        assert!(near(&middle(0, 0, CELL / 2), [220, 20, 20]));
        assert!(
            near(&middle(1, 0, CELL / 2), [58, 61, 67]),
            "an empty place"
        );
        assert!(
            near(&middle(1, 1, CELL / 2), [58, 61, 67]),
            "an unreadable one"
        );
        for (across, colour) in [
            (40, [20, 20, 220]),
            (120, [220, 220, 20]),
            (200, [20, 20, 220]),
        ] {
            assert!(near(&middle(0, 1, across), colour), "at {across}");
        }
        assert!(draw(&[]).is_err());
    }
}
