//! Versioned software dithering for final physical-size Reader images,
//! delegating core LUTs and serpentine Q8 error diffusion to `kindle-imaging`.

use anyhow::{Result, anyhow};
use image::GrayImage;
use serde::{Deserialize, Serialize};

pub(super) use kindle_imaging::BAYER8_TABLES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpatialDither {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "bayer8_v1")]
    Bayer8,
    #[serde(rename = "floyd_steinberg_q8_v1")]
    FloydSteinberg,
}

impl SpatialDither {
    pub const fn key(self) -> &'static str {
        self.into_kit().key()
    }

    const fn into_kit(self) -> kindle_imaging::SpatialDither {
        match self {
            Self::Off => kindle_imaging::SpatialDither::Off,
            Self::Bayer8 => kindle_imaging::SpatialDither::Bayer8,
            Self::FloydSteinberg => kindle_imaging::SpatialDither::FloydSteinberg,
        }
    }
}

pub fn apply(image: &mut GrayImage, algorithm: SpatialDither) -> Result<()> {
    apply_with_cancel(image, algorithm, super::check_decode_cancelled)
}

fn apply_with_cancel(
    image: &mut GrayImage,
    algorithm: SpatialDither,
    check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    kindle_imaging::apply_spatial_dither_with_cancel(
        image.as_mut(),
        width,
        height,
        algorithm.into_kit(),
        check,
    )
    .map_err(|err| match err {
        Ok(img_err) => anyhow!(img_err),
        Err(cancel_err) => cancel_err,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    const ALGORITHMS: [SpatialDither; 3] = [
        SpatialDither::Off, SpatialDither::Bayer8, SpatialDither::FloydSteinberg,
    ];

    #[test]
    fn all_modes_preserve_native_levels_and_do_not_touch_tail_storage() {
        for algorithm in ALGORITHMS {
            let mut storage = Vec::new();
            for _ in 0..9 { storage.extend((0..=15).map(|level| level * 17)); }
            storage.extend([3, 42, 254]);
            let mut image = GrayImage::from_raw(16, 9, storage.clone()).unwrap();
            apply(&mut image, algorithm).unwrap();
            assert_eq!(image.as_raw(), &storage);
            let mut empty = GrayImage::new(0, 0);
            apply(&mut empty, algorithm).unwrap();
        }
    }

    #[test]
    fn off_has_sixteen_uniform_bands() {
        let mut image = GrayImage::from_fn(256, 9, |x, _| Luma([x as u8]));
        apply(&mut image, SpatialDither::Off).unwrap();
        for (x, _, pixel) in image.enumerate_pixels() {
            assert_eq!(pixel.0[0], (((x + 8) / 17) * 17) as u8);
            assert_eq!(pixel, image.get_pixel(x, 0));
        }
        assert_eq!(image.as_raw().iter().collect::<std::collections::HashSet<_>>().len(), 16);
    }

    #[test]
    fn bayer_phase_uses_xy_even_with_odd_widths_and_chunk_boundaries() {
        let mut image = GrayImage::from_pixel(521, 17, Luma([128]));
        apply(&mut image, SpatialDither::Bayer8).unwrap();
        for (x, y, pixel) in image.enumerate_pixels() {
            assert_eq!(pixel, image.get_pixel(x % 8, y % 8));
            assert!(matches!(pixel.0[0], 119 | 136));
        }
        let upper = (0..8).flat_map(|y| (0..8).map(move |x| (x, y)))
            .filter(|(x, y)| image.get_pixel(*x, *y).0[0] == 136).count();
        assert_eq!(upper, 34);
    }

    #[test]
    fn both_dithers_resolve_all_input_tones_with_native_output_levels() {
        for algorithm in [SpatialDither::Bayer8, SpatialDither::FloydSteinberg] {
            let mut previous_sum = None;
            for tone in 0..=255 {
                let mut image = GrayImage::from_pixel(96, 96, Luma([tone]));
                apply(&mut image, algorithm).unwrap();
                assert!(image.as_raw().iter().all(|value| value % 17 == 0));
                let sum: u32 = (16..80).flat_map(|y| (16..80).map(move |x| (x, y)))
                    .map(|(x, y)| u32::from(image.get_pixel(x, y).0[0])).sum();
                if let Some(previous) = previous_sum { assert!(sum > previous); }
                assert!((f64::from(sum) / 4096.0 - f64::from(tone)).abs() < 0.25);
                previous_sum = Some(sum);
            }
        }
    }

    #[test]
    fn cancellation_is_checked_inside_wide_rows() {
        for algorithm in ALGORITHMS {
            let mut image = GrayImage::from_pixel(4096, 2, Luma([128]));
            let mut checks = 0;
            let result = apply_with_cancel(&mut image, algorithm, || {
                checks += 1;
                anyhow::ensure!(checks < 4, "Cancelled test work");
                Ok(())
            });
            assert!(result.is_err());
            assert_eq!(checks, 4);
            assert_eq!(image.get_pixel(2048, 0).0[0], 128);
        }
    }
}
