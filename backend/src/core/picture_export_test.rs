use super::*;
use image::Rgba;

fn png(picture: &RgbaImage) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn wanted(format: Format, width: Option<u32>, height: Option<u32>) -> Wanted {
    Wanted {
        format,
        width,
        height,
        quality: None,
        seamless: false,
    }
}

/// A smooth pattern that repeats exactly every `side` pixels.
fn tile(width: u32, height: u32) -> RgbaImage {
    let wave = |at: u32, side: u32| {
        let turn = f64::from(at) / f64::from(side) * std::f64::consts::TAU;
        (127.5 + 127.5 * turn.sin()) as u8
    };
    RgbaImage::from_fn(width, height, |x, y| {
        Rgba([wave(x, width), wave(y, height), wave(x + y, width), 255])
    })
}

#[test]
fn each_format_comes_out_as_itself_in_the_size_asked() {
    let source = png(&tile(120, 60));
    for (format, expected) in [
        (Format::Webp, image::ImageFormat::WebP),
        (Format::Png, image::ImageFormat::Png),
        (Format::Jpeg, image::ImageFormat::Jpeg),
    ] {
        let done = export(&source, wanted(format, Some(40), None)).unwrap();
        assert_eq!((done.width, done.height), (40, 20));
        assert_eq!(image::guess_format(&done.bytes).unwrap(), expected);
        let read = image::load_from_memory(&done.bytes).unwrap();
        assert_eq!((read.width(), read.height()), (40, 20));
        let original = tile(120, 60);
        let whole = export(&source, wanted(format, None, None)).unwrap();
        let read = image::load_from_memory(&whole.bytes).unwrap().into_rgb8();
        let gap = read
            .enumerate_pixels()
            .map(|(x, y, p)| u64::from(p[0].abs_diff(original.get_pixel(x, y)[0])))
            .sum::<u64>()
            / u64::from(120 * 60u32);
        assert!(gap < 6, "{format:?} is {gap} away from its source");
    }
}

#[test]
fn proportions_are_kept_inside_the_box_asked() {
    assert_eq!(fitted((200, 100), Some(50), Some(50)).unwrap(), (50, 25));
    assert_eq!(fitted((200, 100), None, Some(50)).unwrap(), (100, 50));
    assert_eq!(fitted((200, 1), Some(10), None).unwrap(), (10, 1));
    assert!(fitted((200, 100), Some(40_000), None).is_err());
}

#[test]
fn what_would_fill_the_memory_is_refused_before_it_is_allocated() {
    // Sides with no common divisor cost no more than others.
    assert!(working_bytes((4093, 4096), (2047, 2048)) < 512 * 1024 * 1024);
    assert!(working_bytes((8192, 8192), (4096, 4096)) <= MAX_WORKING_BYTES);
    assert!(working_bytes((16_383, 16_383), (16_000, 16_000)) > MAX_WORKING_BYTES);
    let source = png(&tile(8, 8));
    let refused = export(&source, wanted(Format::Png, Some(MAX_SIDE), None)).unwrap_err();
    assert!(refused.to_string().contains("smaller size"), "{refused}");
}

#[test]
fn a_tile_still_tiles_after_a_resize() {
    for (from, to) in [
        ((96, 96), (64, 64)),
        ((100, 80), (35, 28)),
        ((64, 64), (96, 96)),
        ((61, 53), (37, 32)),
    ] {
        let source = tile(from.0, from.1);
        let small = resize(&source, to, true);
        assert_eq!(small.dimensions(), to);
        // Two copies side by side, resized as one picture, are the reference.
        let four = RgbaImage::from_fn(from.0 * 3, from.1 * 3, |x, y| {
            *source.get_pixel(x % from.0, y % from.1)
        });
        let four = imageops::resize(&four, to.0 * 3, to.1 * 3, FilterType::Lanczos3);
        for (x, y, pixel) in small.enumerate_pixels() {
            let reference = four.get_pixel(x + to.0, y + to.1);
            for (one, other) in pixel.0.iter().zip(reference.0) {
                assert!(one.abs_diff(other) <= 1, "{from:?} {to:?} at {x},{y}");
            }
        }
    }
}

#[test]
fn transparency_stays_except_in_a_jpeg_where_it_is_white() {
    let clear = RgbaImage::from_pixel(16, 16, Rgba([10, 20, 30, 0]));
    let source = png(&clear);
    for format in [Format::Webp, Format::Png] {
        let done = export(&source, wanted(format, None, None)).unwrap();
        let read = image::load_from_memory(&done.bytes).unwrap().into_rgba8();
        assert_eq!(read.get_pixel(8, 8)[3], 0, "{format:?}");
    }
    let done = export(&source, wanted(Format::Jpeg, None, None)).unwrap();
    let read = image::load_from_memory(&done.bytes).unwrap().into_rgb8();
    assert!(read.get_pixel(8, 8).0.iter().all(|c| *c > 250));
}

#[test]
fn what_is_not_a_picture_or_a_wrong_quality_is_refused() {
    assert!(export(b"words", wanted(Format::Png, None, None)).is_err());
    let mut asked = wanted(Format::Webp, None, None);
    asked.quality = Some(0);
    assert!(export(&png(&tile(8, 8)), asked).is_err());
    let light = |quality| {
        let mut asked = wanted(Format::Webp, None, None);
        asked.quality = Some(quality);
        export(&png(&tile(256, 256)), asked).unwrap().bytes.len()
    };
    assert!(light(20) < light(95));
}
