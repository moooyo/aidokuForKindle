//! A bounded intermediate buffer for the existing grayscale Lanczos3 resize.
//!
//! Sampling coordinates, normalization, accumulation order, and final rounding
//! match `image` 0.25.10. Each output row is sampled vertically before it is
//! sampled horizontally, without retaining an entire `Rgba32FImage`.

use anyhow::Result;
use image::GrayImage;

use super::check_decode_cancelled;

/// Resize inside the caller's existing decode permit and cancellation scope.
pub(super) fn resize_gray(source: &GrayImage, width: u32, height: u32) -> Result<GrayImage> {
    let (source_width, source_height) = source.dimensions();
    let pixels = kindle_imaging::resize_gray_with_cancel(
        source.as_raw(),
        source_width,
        source_height,
        width,
        height,
        kindle_imaging::ResizeFilter::Lanczos3,
        check_decode_cancelled,
    )
    .map_err(|err| match err {
        Ok(img_err) => anyhow::anyhow!(img_err),
        Err(cancel_err) => cancel_err,
    })?;
    GrayImage::from_raw(width, height, pixels)
        .ok_or_else(|| anyhow::anyhow!("Resized grayscale dimensions mismatch"))
}

#[cfg(test)]
mod tests {
    use image::{GrayImage, Luma, imageops};

    use super::resize_gray;

    fn compare(source: &GrayImage, width: u32, height: u32) {
        let actual = resize_gray(source, width, height).unwrap();
        let expected = imageops::resize(source, width, height, imageops::FilterType::Lanczos3);
        assert_eq!(actual.dimensions(), expected.dimensions());
        assert_eq!(actual.as_raw().len(), expected.as_raw().len());
        if let Some(position) = actual
            .as_raw()
            .iter()
            .zip(expected.as_raw())
            .position(|(actual, expected)| actual != expected)
        {
            panic!(
                "Lanczos3 mismatch for {:?} -> ({width}, {height}) at ({}, {}): {} != {}",
                source.dimensions(),
                position % width as usize,
                position / width as usize,
                actual.as_raw()[position],
                expected.as_raw()[position]
            );
        }
    }

    #[test]
    fn preserves_empty_images_and_identity() {
        for (source_width, source_height) in [(0, 0), (0, 7), (7, 0), (1, 1), (17, 29)] {
            let source = GrayImage::from_fn(source_width, source_height, |x, y| {
                Luma([(x.wrapping_mul(13).wrapping_add(y.wrapping_mul(17))) as u8])
            });
            compare(&source, source_width, source_height);
            for (width, height) in [(0, 0), (0, 7), (7, 0), (1, 1), (13, 19)] {
                compare(&source, width, height);
            }
        }
        let source = GrayImage::from_raw(1, 1, vec![7, 91, 255]).unwrap();
        compare(&source, 1, 1);
    }

    #[test]
    fn matches_gradients_edges_and_extreme_aspect_ratios() {
        for (source_width, source_height, width, height) in [
            (1, 257, 89, 1),
            (257, 1, 1, 89),
            (1, 1, 257, 129),
            (2, 2, 1, 1),
            (3, 5, 151, 97),
            (151, 97, 3, 5),
            (257, 193, 113, 79),
            (257, 193, 513, 387),
            (32_768, 2, 1, 113),
            (2, 32_768, 113, 1),
        ] {
            for pattern in 0..4 {
                let source = GrayImage::from_fn(source_width, source_height, |x, y| {
                    Luma([match pattern {
                        0 => x.wrapping_add(y) as u8,
                        1 => u8::from((x + y) % 2 == 0) * 255,
                        2 => u8::from(x < source_width / 2 && y < source_height / 2) * 255,
                        _ => 255,
                    }])
                });
                compare(&source, width, height);
            }
        }
    }

    #[test]
    fn matches_deterministic_random_images_and_dimensions() {
        let mut state = 0xa92e_3d17_54bc_806f_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u32
        };
        for _ in 0..768 {
            let source_width = next() % 97 + 1;
            let source_height = next() % 97 + 1;
            let width = next() % 131 + 1;
            let height = next() % 131 + 1;
            let source =
                GrayImage::from_fn(source_width, source_height, |_, _| Luma([next() as u8]));
            compare(&source, width, height);
        }
    }

    #[test]
    fn matches_every_adjacent_eight_bit_value_pair() {
        // Every possible adjacent pair appears once in each orientation.
        let horizontal = GrayImage::from_fn(512, 256, |x, y| {
            Luma([if x % 2 == 0 { (x / 2) as u8 } else { y as u8 }])
        });
        let vertical = imageops::rotate90(&horizontal);
        for source in [&horizontal, &vertical] {
            for (width, height) in [(1, 1), (257, 129), (1023, 513), (512, 128), (256, 256)] {
                compare(source, width, height);
            }
        }
    }

    #[test]
    fn observes_the_callers_decode_cancellation_scope() {
        let cancellation = super::super::DecodeCancellation::new();
        let error = super::super::with_background_decode(Some(&cancellation), || {
            cancellation.cancel();
            resize_gray(&GrayImage::new(1, 1), 2, 2)
        })
        .unwrap_err();
        assert!(super::super::is_decode_cancelled(&error));
    }
}
