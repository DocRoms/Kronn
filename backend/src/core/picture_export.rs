//! A picture of the library in the format and size a project wants (KT-2728). Its
//! proportions are kept, nothing is cropped, and one made to be tiled still tiles.

use std::io::Cursor;

use anyhow::{bail, ensure, Context, Result};
use image::codecs::{jpeg::JpegEncoder, png::PngEncoder};
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, RgbaImage};

/// The largest side read or written: WebP goes no further.
pub const MAX_SIDE: u32 = 16_383;
const MAX_DECODED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_WORKING_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const DEFAULT_QUALITY: u8 = 85;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Webp,
    Png,
    Jpeg,
}

impl Format {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "webp" => Self::Webp,
            "png" => Self::Png,
            "jpeg" | "jpg" => Self::Jpeg,
            _ => return None,
        })
    }

    pub fn of(media_type: &str) -> Option<Self> {
        Self::parse(media_type.strip_prefix("image/")?)
    }

    pub fn media_type(self) -> &'static str {
        match self {
            Self::Webp => "image/webp",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Wanted {
    pub format: Format,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// 1 to 100. WebP and JPEG only; a WebP at 100 loses nothing.
    pub quality: Option<u8>,
    /// Its left edge continues its right one, and its top its bottom.
    pub seamless: bool,
}

#[derive(Debug)]
pub struct Exported {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// `None` for a PNG, which has none.
    pub quality: Option<u8>,
}

/// The size that fits in what was asked, with the picture's proportions.
fn fitted(from: (u32, u32), width: Option<u32>, height: Option<u32>) -> Result<(u32, u32)> {
    let (w, h) = (f64::from(from.0), f64::from(from.1));
    let scale = match (width, height) {
        (None, None) => return Ok(from),
        (Some(width), None) => f64::from(width) / w,
        (None, Some(height)) => f64::from(height) / h,
        (Some(width), Some(height)) => (f64::from(width) / w).min(f64::from(height) / h),
    };
    let side = |length: f64| (length * scale).round().max(1.0);
    let (width, height) = (side(w), side(h));
    ensure!(
        width <= f64::from(MAX_SIDE) && height <= f64::from(MAX_SIDE),
        "the picture would be larger than {MAX_SIDE} pixels on a side"
    );
    Ok((width as u32, height as u32))
}

/// What a resize holds at its worst: both pictures, and the one in between, resized on
/// one side only and in floating point.
fn working_bytes(from: (u32, u32), to: (u32, u32)) -> u64 {
    let area = |width: u32, height: u32| u64::from(width) * u64::from(height);
    let between = if from == to {
        0
    } else {
        area(from.0, to.1) * 16
    };
    area(from.0, from.1) * 4 + between + area(to.0, to.1) * 8
}

/// The source pixels one output pixel is made of, and their shares. Past an edge they
/// come from the opposite one, so the result repeats as the source does.
fn wrapped_shares(from: u32, to: u32) -> Vec<Vec<(usize, f32)>> {
    let ratio = f64::from(from) / f64::from(to);
    // Lanczos3 reaches three pixels of the smaller of the two pictures.
    let scale = ratio.max(1.0);
    let lanczos = |x: f64| {
        let wave = |x: f64| {
            if x == 0.0 {
                1.0
            } else {
                (x * std::f64::consts::PI).sin() / (x * std::f64::consts::PI)
            }
        };
        if x.abs() < 3.0 {
            wave(x) * wave(x / 3.0)
        } else {
            0.0
        }
    };
    (0..to)
        .map(|at| {
            let center = (f64::from(at) + 0.5) * ratio - 0.5;
            let first = (center - 3.0 * scale).floor() as i64;
            let last = (center + 3.0 * scale).ceil() as i64;
            let shares: Vec<(usize, f64)> = (first..=last)
                .map(|place| {
                    let share = lanczos((place as f64 - center) / scale);
                    (place.rem_euclid(i64::from(from)) as usize, share)
                })
                .collect();
            let sum: f64 = shares.iter().map(|(_, share)| share).sum();
            shares
                .into_iter()
                .map(|(place, share)| (place, (share / sum) as f32))
                .collect()
        })
        .collect()
}

fn resize_wrapped(picture: &RgbaImage, to: (u32, u32)) -> RgbaImage {
    let (width, line) = (picture.width() as usize, picture.width() as usize * 4);
    let source = picture.as_raw();
    let mut between = vec![0f32; line * to.1 as usize];
    for (row, shares) in between
        .chunks_exact_mut(line)
        .zip(wrapped_shares(picture.height(), to.1))
    {
        for (y, share) in shares {
            for (sum, value) in row.iter_mut().zip(&source[y * line..(y + 1) * line]) {
                *sum += f32::from(*value) * share;
            }
        }
    }
    let columns = wrapped_shares(width as u32, to.0);
    RgbaImage::from_fn(to.0, to.1, |x, y| {
        let row = &between[y as usize * line..(y as usize + 1) * line];
        image::Rgba(std::array::from_fn(|channel| {
            let sum: f32 = columns[x as usize]
                .iter()
                .map(|(place, share)| row[place * 4 + channel] * share)
                .sum();
            sum.round().clamp(0.0, 255.0) as u8
        }))
    })
}

fn resize(picture: &RgbaImage, to: (u32, u32), seamless: bool) -> RgbaImage {
    if picture.dimensions() == to {
        picture.clone()
    } else if seamless {
        resize_wrapped(picture, to)
    } else {
        imageops::resize(picture, to.0, to.1, FilterType::Lanczos3)
    }
}

/// JPEG has no transparency: what is behind is white.
fn on_white(picture: &RgbaImage) -> image::RgbImage {
    image::RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0;
        let over = |c: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    })
}

pub fn export(bytes: &[u8], wanted: Wanted) -> Result<Exported> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .context("this picture cannot be read")?;
    let orientation = decoder.orientation()?;
    let profile = decoder.icc_profile()?;
    let mut picture = DynamicImage::from_decoder(decoder).context("this picture cannot be read")?;
    picture.apply_orientation(orientation);
    let opaque = !picture.color().has_alpha();
    let picture = picture.into_rgba8();
    let (width, height) = fitted(picture.dimensions(), wanted.width, wanted.height)?;
    ensure!(
        working_bytes(picture.dimensions(), (width, height)) <= MAX_WORKING_BYTES,
        "this picture is too large to convert to {width} × {height}: ask for a smaller size"
    );
    let picture = resize(&picture, (width, height), wanted.seamless);
    let quality = wanted.quality.unwrap_or(DEFAULT_QUALITY);
    ensure!(
        (1..=100).contains(&quality),
        "the quality goes from 1 to 100"
    );
    let rgb = || DynamicImage::ImageRgba8(picture.clone()).into_rgb8();
    let mut out = Vec::new();
    match wanted.format {
        Format::Png => {
            let mut encoder = PngEncoder::new(&mut out);
            if let Some(profile) = profile {
                encoder.set_icc_profile(profile)?;
            }
            if opaque {
                encoder.write_image(&rgb(), width, height, image::ExtendedColorType::Rgb8)?;
            } else {
                encoder.write_image(&picture, width, height, image::ExtendedColorType::Rgba8)?;
            }
        }
        Format::Jpeg => {
            let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
            if let Some(profile) = profile {
                encoder.set_icc_profile(profile)?;
            }
            encoder.write_image(
                &on_white(&picture),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )?;
        }
        Format::Webp => {
            let mut encoder = image_webp::WebPEncoder::new(&mut out);
            if let Some(profile) = profile {
                encoder.set_icc_profile(profile);
            }
            let mut params = image_webp::EncoderParams::default();
            params.use_lossy = quality < 100;
            params.lossy_quality = quality;
            encoder.set_params(params);
            if opaque {
                encoder.encode(&rgb(), width, height, image_webp::ColorType::Rgb8)?;
            } else {
                encoder.encode(&picture, width, height, image_webp::ColorType::Rgba8)?;
            }
        }
    }
    if out.is_empty() {
        bail!("nothing was written");
    }
    Ok(Exported {
        bytes: out,
        width,
        height,
        quality: (wanted.format != Format::Png).then_some(quality),
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "picture_export_test.rs"]
mod picture_export_test;
