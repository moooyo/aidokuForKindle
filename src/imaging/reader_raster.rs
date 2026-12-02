//! BiliComics reader raster preparation, adapted to Aidoku's decode scope.
//!
//! Triangle sampling and exact byte conversion come from BiliComics commit
//! `0e2b816b13aef5b0fe5cad87be4e85c0d75e088d`, `src/reader/triangle.rs`.
//! The Bayer tables come from that commit's `src/reader.rs`. The Triangle
//! specialization derives from image 0.25.10 under MIT OR Apache-2.0; both
//! upstream licenses and provenance are in `vendor/image-triangle-reference-0.25.10/`.
//! Keep the vertical-first f32 operation order and crop-local Bayer phase.

use std::mem::size_of;

use anyhow::{Context, Result};
use image::{GenericImageView, GrayImage};

use super::check_decode_cancelled;

const WEIGHT_BLOCK: usize = 64;
const PIXEL_BLOCK: usize = 256;
const COPY_BLOCK_BYTES: usize = 64 * 1024;
const HORIZONTAL_PLAN_BYTES: usize = 256 * 1024;

/// Optional contrast + Bayer/uniform tone LUTs fused directly into each L1-hot
/// output row during Triangle resampling.
pub(super) struct PostLuts {
    tables: [[u8; 256]; 16],
    dither: bool,
}

impl PostLuts {
    /// Pre-compose contrast and BiliComics Bayer/uniform quantization into 16
    /// phase tables (4 KB total) so resize + contrast + quantize share one RAM write.
    pub(super) fn compose(contrast: i32, dither: bool) -> Self {
        let contrast_lut = super::contrast_table(contrast);
        let mut tables = [[0_u8; 256]; 16];
        if dither {
            for phase in 0..16 {
                for v in 0..256 {
                    tables[phase][v] = TONE_TABLES[phase][usize::from(contrast_lut[v])];
                }
            }
        } else {
            let mut uniform = [0_u8; 256];
            for v in 0..256 {
                uniform[v] = TONE_TABLES[16][usize::from(contrast_lut[v])];
            }
            tables[0] = uniform;
        }
        Self { tables, dither }
    }

    #[inline]
    fn row_tables(&self, y: usize) -> [&[u8; 256]; 4] {
        if self.dither {
            let base = (y & 3) * 4;
            [
                &self.tables[base],
                &self.tables[base + 1],
                &self.tables[base + 2],
                &self.tables[base + 3],
            ]
        } else {
            [
                &self.tables[0],
                &self.tables[0],
                &self.tables[0],
                &self.tables[0],
            ]
        }
    }

    fn apply_row(&self, y: usize, row: &mut [u8]) {
        const _: () = assert!(PIXEL_BLOCK % 4 == 0);
        if self.dither {
            let [t0, t1, t2, t3] = self.row_tables(y);
            let mut chunks = row.chunks_exact_mut(4);
            for quad in chunks.by_ref() {
                quad[0] = t0[usize::from(quad[0])];
                quad[1] = t1[usize::from(quad[1])];
                quad[2] = t2[usize::from(quad[2])];
                quad[3] = t3[usize::from(quad[3])];
            }
            let rem_tables = [t0, t1, t2, t3];
            for (i, v) in chunks.into_remainder().iter_mut().enumerate() {
                *v = rem_tables[i][usize::from(*v)];
            }
        } else {
            let t = &self.tables[0];
            for v in row {
                *v = t[usize::from(*v)];
            }
        }
    }
}

/// Resize the already selected immutable grayscale crop inside its decode scope.
pub(super) fn resize_gray(source: &GrayImage, width: u32, height: u32) -> Result<GrayImage> {
    resize_region_with_plan_budget(source, width, height, HORIZONTAL_PLAN_BYTES, None, None)
}

pub(super) fn resize_gray_with_post(
    source: &GrayImage,
    width: u32,
    height: u32,
    post: Option<&PostLuts>,
) -> Result<GrayImage> {
    resize_region_with_plan_budget(source, width, height, HORIZONTAL_PLAN_BYTES, None, post)
}

#[cfg(test)]
fn resize_with_plan_budget(
    source: &GrayImage,
    width: u32,
    height: u32,
    plan_budget: usize,
) -> Result<GrayImage> {
    resize_region_with_plan_budget(source, width, height, plan_budget, None, None)
}

#[allow(dead_code)]
pub(super) fn resize_region_gray(
    source: &GrayImage,
    width: u32,
    height: u32,
    left: f64,
    top: f64,
    region_width: f64,
    region_height: f64,
) -> Result<GrayImage> {
    resize_region_with_plan_budget(
        source,
        width,
        height,
        HORIZONTAL_PLAN_BYTES,
        Some((left, top, region_width, region_height)),
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resize_region_gray_with_post(
    source: &GrayImage,
    width: u32,
    height: u32,
    left: f64,
    top: f64,
    region_width: f64,
    region_height: f64,
    post: Option<&PostLuts>,
) -> Result<GrayImage> {
    resize_region_with_plan_budget(
        source,
        width,
        height,
        HORIZONTAL_PLAN_BYTES,
        Some((left, top, region_width, region_height)),
        post,
    )
}

struct HorizontalTri3 {
    first: Vec<u32>,
    w0: Vec<f32>,
    w1: Vec<f32>,
    w2: Vec<f32>,
}

impl HorizontalTri3 {
    fn from_plan(plan: &HorizontalPlan) -> Option<Self> {
        let count = plan.columns.len();
        if count == 0 || plan.columns.iter().any(|c| c.length == 0 || c.length > 3) {
            return None;
        }
        let mut first = Vec::with_capacity(count);
        let mut w0 = Vec::with_capacity(count);
        let mut w1 = Vec::with_capacity(count);
        let mut w2 = Vec::with_capacity(count);
        for column in &plan.columns {
            let weights = plan.weights(column);
            first.push(column.first as u32);
            w0.push(weights[0]);
            w1.push(weights.get(1).copied().unwrap_or(0.0));
            w2.push(weights.get(2).copied().unwrap_or(0.0));
        }
        Some(Self { first, w0, w1, w2 })
    }
}

fn resize_region_with_plan_budget(
    source: &GrayImage,
    width: u32,
    height: u32,
    plan_budget: usize,
    region: Option<(f64, f64, f64, f64)>,
    post: Option<&PostLuts>,
) -> Result<GrayImage> {
    check_decode_cancelled()?;
    let (source_width, source_height) = source.dimensions();
    if source_width == 0 || source_height == 0 || width == 0 || height == 0 {
        return Ok(source.buffer_with_dimensions(width, height));
    }
    if source.dimensions() == (width, height)
        && region.is_none_or(|r| r == (0.0, 0.0, f64::from(source_width), f64::from(source_height)))
    {
        let mut output = source.buffer_with_dimensions(width, height);
        let length = width as usize * height as usize;
        let output_pixels: &mut [u8] = output.as_mut();
        if let Some(post) = post {
            let row_w = width as usize;
            for (y, (dst_row, src_row)) in output_pixels[..length]
                .chunks_exact_mut(row_w)
                .zip(source.as_raw()[..length].chunks_exact(row_w))
                .enumerate()
            {
                check_decode_cancelled()?;
                dst_row.copy_from_slice(src_row);
                post.apply_row(y, dst_row);
            }
        } else {
            for first in (0..length).step_by(COPY_BLOCK_BYTES) {
                check_decode_cancelled()?;
                let end = (first + COPY_BLOCK_BYTES).min(length);
                output_pixels[first..end].copy_from_slice(&source.as_raw()[first..end]);
            }
        }
        check_decode_cancelled()?;
        return Ok(output);
    }

    let (left, top, rw, rh) =
        region.unwrap_or((0.0, 0.0, f64::from(source_width), f64::from(source_height)));
    let vertical = Axis::region(source_height, height, top, rh);
    let horizontal = Axis::region(source_width, width, left, rw);
    let plan = HorizontalPlan::build(&horizontal, width, plan_budget)?;
    let kernels = super::cover_kernels::available();
    let tri3 = if kernels.is_some() {
        plan.as_ref().and_then(HorizontalTri3::from_plan)
    } else {
        None
    };
    let stride = source_width as usize;
    let mut row = Vec::new();
    // Pad with 2 trailing 0.0f elements so 1..3-tap horizontal NEON reads stay in bounds.
    row.try_reserve_exact(stride + 2)
        .context("Reserve the reader's bounded Triangle row")?;
    row.resize(stride + 2, 0.0_f32);
    let mut output = source.buffer_with_dimensions(width, height);
    let pixels = source.as_raw();
    let mut vertical_weights = Vec::new();
    let mut horizontal_weights = Vec::new();

    for (y, output_row) in output.as_mut().chunks_exact_mut(width as usize).enumerate() {
        check_decode_cancelled()?;
        let first = vertical.weights(y as u32, &mut vertical_weights)? as usize;
        // Accumulate contiguous source rows. Every output component still sees
        // the same increasing-y f32 multiply/add sequence as the reference.
        if let Some(kernels) = kernels {
            let source_rows =
                &pixels[first * stride..(first + vertical_weights.len()) * stride];
            kernels.accumulate_init(&mut row[..stride], source_rows, &vertical_weights)?;
        } else {
            row[..stride].fill(0.0);
            for (offset, weight) in vertical_weights.iter().enumerate() {
                let start = (first + offset) * stride;
                let source_row = &pixels[start..start + stride];
                for (values, source) in row[..stride]
                    .chunks_mut(PIXEL_BLOCK)
                    .zip(source_row.chunks(PIXEL_BLOCK))
                {
                    check_decode_cancelled()?;
                    for (value, sample) in values.iter_mut().zip(source) {
                        *value += f32::from(*sample) * *weight;
                    }
                }
            }
        }
        if let (Some(kernels), Some(tri3)) = (kernels, &tri3) {
            let row_luts = post.map(|p| p.row_tables(y));
            for first_x in (0..output_row.len()).step_by(PIXEL_BLOCK) {
                check_decode_cancelled()?;
                let end_x = (first_x + PIXEL_BLOCK).min(output_row.len());
                kernels.horiz_triangle3_lut(
                    &mut output_row[first_x..end_x],
                    &row,
                    &tri3.first[first_x..end_x],
                    &tri3.w0[first_x..end_x],
                    &tri3.w1[first_x..end_x],
                    &tri3.w2[first_x..end_x],
                    row_luts,
                );
            }
        } else if let Some(plan) = &plan {
            for first_x in (0..output_row.len()).step_by(PIXEL_BLOCK) {
                check_decode_cancelled()?;
                let end_x = (first_x + PIXEL_BLOCK).min(output_row.len());
                for x in first_x..end_x {
                    let column = &plan.columns[x];
                    let weights = plan.weights(column);
                    let samples = &row[column.first..column.first + column.length];
                    let value = accumulate_slice(weights, samples)?;
                    output_row[x] = nearest_u8(value);
                }
            }
            if let Some(post) = post {
                post.apply_row(y, output_row);
            }
        } else {
            // BiliComics' full-matrix fallback is deliberately not retained:
            // recomputing one column's coefficients bounds pixel scratch space
            // to this single source-width row even for extreme aspect ratios.
            for (x, pixel) in output_row.iter_mut().enumerate() {
                if x % PIXEL_BLOCK == 0 {
                    check_decode_cancelled()?;
                }
                let first = horizontal.weights(x as u32, &mut horizontal_weights)? as usize;
                let samples = &row[first..first + horizontal_weights.len()];
                let value = accumulate_slice(&horizontal_weights, samples)?;
                *pixel = nearest_u8(value);
            }
            if let Some(post) = post {
                post.apply_row(y, output_row);
            }
        }
    }
    check_decode_cancelled()?;
    Ok(output)
}

#[inline]
fn accumulate_slice(weights: &[f32], samples: &[f32]) -> Result<f32> {
    match (weights, samples) {
        ([w0], [s0]) => Ok(0.0_f32 + *s0 * *w0),
        ([w0, w1], [s0, s1]) => Ok((0.0_f32 + *s0 * *w0) + *s1 * *w1),
        ([w0, w1, w2], [s0, s1, s2]) => Ok(((0.0_f32 + *s0 * *w0) + *s1 * *w1) + *s2 * *w2),
        _ => {
            let mut total = 0.0_f32;
            if weights.len() <= WEIGHT_BLOCK {
                for (&sample, &weight) in samples.iter().zip(weights) {
                    total += sample * weight;
                }
            } else {
                for (sample_chunk, weight_chunk) in
                    samples.chunks(WEIGHT_BLOCK).zip(weights.chunks(WEIGHT_BLOCK))
                {
                    check_decode_cancelled()?;
                    for (&sample, &weight) in sample_chunk.iter().zip(weight_chunk) {
                        total += sample * weight;
                    }
                }
            }
            Ok(total)
        }
    }
}

/// Exact BiliComics conversion of clamp, round-away and saturating u8 cast.
#[inline]
fn nearest_u8(value: f32) -> u8 {
    let bits = value.to_bits();
    if bits < 0x3f00_0000 || bits > 0x7f80_0000 {
        return 0;
    }
    if bits >= 0x437f_0000 {
        return 255;
    }
    let shift = 150 - (bits >> 23);
    let significand = (bits & 0x007f_ffff) | 0x0080_0000;
    ((significand + (1_u32 << (shift - 1))) >> shift) as u8
}

struct HorizontalColumn {
    first: usize,
    offset: usize,
    length: usize,
}

struct HorizontalPlan {
    columns: Vec<HorizontalColumn>,
    coefficients: Vec<f32>,
}

fn plan_bytes(columns: usize, coefficients: usize) -> Option<usize> {
    columns
        .checked_mul(size_of::<HorizontalColumn>())?
        .checked_add(coefficients.checked_mul(size_of::<f32>())?)
}

impl HorizontalPlan {
    fn build(axis: &Axis, width: u32, budget: usize) -> Result<Option<Self>> {
        check_decode_cancelled()?;
        let count = width as usize;
        if plan_bytes(count, 0).is_none_or(|bytes| bytes > budget) {
            return Ok(None);
        }
        let mut coefficient_count = 0_usize;
        for x in 0..width {
            if x as usize % WEIGHT_BLOCK == 0 {
                check_decode_cancelled()?;
            }
            let range = axis.range(x);
            let Some(length) = coefficient_count.checked_add((range.end - range.first) as usize)
            else {
                return Ok(None);
            };
            if plan_bytes(count, length).is_none_or(|bytes| bytes > budget) {
                return Ok(None);
            }
            coefficient_count = length;
        }
        let mut plan = Self {
            columns: Vec::new(),
            coefficients: Vec::new(),
        };
        if plan.columns.try_reserve_exact(count).is_err()
            || plan_bytes(plan.columns.capacity(), coefficient_count)
                .is_none_or(|bytes| bytes > budget)
        {
            return Ok(None);
        }
        check_decode_cancelled()?;
        if plan
            .coefficients
            .try_reserve_exact(coefficient_count)
            .is_err()
            || plan_bytes(plan.columns.capacity(), plan.coefficients.capacity())
                .is_none_or(|bytes| bytes > budget)
        {
            return Ok(None);
        }
        for x in 0..width {
            if x as usize % WEIGHT_BLOCK == 0 {
                check_decode_cancelled()?;
            }
            let range = axis.range(x);
            let offset = plan.coefficients.len();
            let Some(end) = offset.checked_add((range.end - range.first) as usize) else {
                return Ok(None);
            };
            if end > coefficient_count || end > plan.coefficients.capacity() {
                return Ok(None);
            }
            axis.append_weights(range, &mut plan.coefficients)?;
            plan.columns.push(HorizontalColumn {
                first: range.first as usize,
                offset,
                length: plan.coefficients.len() - offset,
            });
        }
        check_decode_cancelled()?;
        Ok(Some(plan))
    }

    fn weights(&self, column: &HorizontalColumn) -> &[f32] {
        &self.coefficients[column.offset..column.offset + column.length]
    }
}

#[derive(Clone, Copy)]
struct AxisRange {
    first: u32,
    end: u32,
    center: f32,
}

struct Axis {
    source_length: u32,
    offset: f32,
    ratio: f32,
    sampling_ratio: f32,
    support: f32,
}

impl Axis {
    fn new(source_length: u32, target_length: u32) -> Self {
        Self::region(source_length, target_length, 0.0, f64::from(source_length))
    }
    fn region(source_length: u32, target_length: u32, offset: f64, length: f64) -> Self {
        let ratio = length as f32 / target_length as f32;
        let sampling_ratio = if ratio < 1.0 { 1.0 } else { ratio };
        Self {
            source_length,
            offset: offset as f32,
            ratio,
            sampling_ratio,
            support: 1.0 * sampling_ratio,
        }
    }

    fn range(&self, position: u32) -> AxisRange {
        let center = self.offset + (position as f32 + 0.5) * self.ratio;
        let first = (center - self.support).floor() as i64;
        let first = first.clamp(0, i64::from(self.source_length) - 1) as u32;
        let end = (center + self.support).ceil() as i64;
        let end = end.clamp(i64::from(first) + 1, i64::from(self.source_length)) as u32;
        AxisRange {
            first,
            end,
            center: center - 0.5,
        }
    }

    fn weights(&self, position: u32, weights: &mut Vec<f32>) -> Result<u32> {
        let range = self.range(position);
        weights.clear();
        self.append_weights(range, weights)?;
        Ok(range.first)
    }

    fn append_weights(&self, range: AxisRange, weights: &mut Vec<f32>) -> Result<()> {
        let start = weights.len();
        let mut sum = 0.0_f32;
        for block in (range.first..range.end).step_by(WEIGHT_BLOCK) {
            check_decode_cancelled()?;
            for position in block..block.saturating_add(WEIGHT_BLOCK as u32).min(range.end) {
                let distance = (position as f32 - range.center) / self.sampling_ratio;
                let value = if distance.abs() < 1.0 {
                    1.0 - distance.abs()
                } else {
                    0.0
                };
                weights.push(value);
                sum += value;
            }
        }
        for weights in weights[start..].chunks_mut(WEIGHT_BLOCK) {
            check_decode_cancelled()?;
            for weight in weights {
                *weight /= sum;
            }
        }
        Ok(())
    }
}

const fn make_tone_tables() -> [[u8; 256]; 17] {
    let bayer: [[i16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let mut tables = [[0_u8; 256]; 17];
    let mut phase = 0;
    while phase < 17 {
        let bias = if phase == 16 {
            0
        } else {
            bayer[phase / 4][phase % 4] - 8
        };
        let mut value = 0;
        while value < 256 {
            let adjusted = value as i16 + bias;
            let adjusted = if adjusted < 0 {
                0
            } else if adjusted > 255 {
                255
            } else {
                adjusted
            } as u16;
            let level = (adjusted + 8) / 17;
            tables[phase][value] = ((if level > 15 { 15 } else { level }) * 17) as u8;
            value += 1;
        }
        phase += 1;
    }
    tables
}

const TONE_TABLES: [[u8; 256]; 17] = make_tone_tables();

/// Apply BiliComics' crop-local ordered dither to the single-channel raster.
pub(super) fn quantize_gray(image: &mut GrayImage, dither: bool) -> Result<()> {
    check_decode_cancelled()?;
    let width = image.width() as usize;
    if width == 0 {
        return Ok(());
    }
    if dither {
        const _: () = assert!(PIXEL_BLOCK % 4 == 0);
    }
    let length = width * image.height() as usize;
    for (y, row) in image.as_mut()[..length].chunks_exact_mut(width).enumerate() {
        if dither {
            let base = (y & 3) * 4;
            let (t0, t1, t2, t3) = (
                &TONE_TABLES[base],
                &TONE_TABLES[base + 1],
                &TONE_TABLES[base + 2],
                &TONE_TABLES[base + 3],
            );
            for first in (0..width).step_by(PIXEL_BLOCK) {
                check_decode_cancelled()?;
                let end = (first + PIXEL_BLOCK).min(width);
                let slice = &mut row[first..end];
                let mut chunks = slice.chunks_exact_mut(4);
                for quad in chunks.by_ref() {
                    quad[0] = t0[usize::from(quad[0])];
                    quad[1] = t1[usize::from(quad[1])];
                    quad[2] = t2[usize::from(quad[2])];
                    quad[3] = t3[usize::from(quad[3])];
                }
                for (rem_idx, value) in chunks.into_remainder().iter_mut().enumerate() {
                    *value = TONE_TABLES[base + rem_idx][usize::from(*value)];
                }
            }
        } else {
            let table = &TONE_TABLES[16];
            for first in (0..width).step_by(PIXEL_BLOCK) {
                check_decode_cancelled()?;
                let end = (first + PIXEL_BLOCK).min(width);
                for value in &mut row[first..end] {
                    *value = table[usize::from(*value)];
                }
            }
        }
    }
    check_decode_cancelled()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        Luma,
        imageops::{self, FilterType},
    };

    fn compare(source: &GrayImage, width: u32, height: u32, budget: usize) {
        let expected = imageops::resize(source, width, height, FilterType::Triangle);
        let actual = resize_with_plan_budget(source, width, height, budget).unwrap();
        assert_eq!(actual.dimensions(), expected.dimensions());
        assert_eq!(
            actual.as_raw(),
            expected.as_raw(),
            "Triangle mismatch for {:?} -> {width}x{height}, plan {budget}",
            source.dimensions()
        );
    }

    #[test]
    fn triangle_matches_bili_reference_for_edges_empty_identity_and_fallback() {
        for (source_width, source_height, width, height) in [
            (0, 0, 3, 5),
            (0, 5, 3, 5),
            (5, 0, 3, 5),
            (3, 5, 0, 7),
            (3, 5, 7, 0),
            (1, 1, 1, 1),
            (17, 29, 17, 29),
            (1, 257, 89, 1),
            (257, 1, 1, 89),
            (3, 5, 151, 97),
            (151, 97, 3, 5),
            (257, 193, 113, 79),
            (257, 193, 513, 387),
            (1024, 3, 17, 23),
            (3, 1024, 23, 17),
        ] {
            for pattern in 0..4 {
                let source = GrayImage::from_fn(source_width, source_height, |x, y| {
                    Luma([match pattern {
                        0 => x.wrapping_mul(13).wrapping_add(y.wrapping_mul(17)) as u8,
                        1 => u8::from((x + y) % 2 == 0) * 255,
                        2 => u8::from(x < source_width / 2 && y < source_height / 2) * 255,
                        _ => 255,
                    }])
                });
                for budget in [0, HORIZONTAL_PLAN_BYTES] {
                    compare(&source, width, height, budget);
                }
            }
        }
        compare(
            &GrayImage::from_raw(1, 1, vec![7, 91, 255]).unwrap(),
            1,
            1,
            HORIZONTAL_PLAN_BYTES,
        );
    }

    #[test]
    fn triangle_matches_bili_reference_for_deterministic_random_images() {
        let mut state = 0xa92e_3d17_54bc_806f_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u32
        };
        for sample in 0..384 {
            let source_width = next() % 97 + 1;
            let source_height = next() % 97 + 1;
            let width = next() % 131 + 1;
            let height = next() % 131 + 1;
            let source =
                GrayImage::from_fn(source_width, source_height, |_, _| Luma([next() as u8]));
            compare(
                &source,
                width,
                height,
                if sample % 2 == 0 {
                    0
                } else {
                    HORIZONTAL_PLAN_BYTES
                },
            );
        }
    }

    #[test]
    fn horizontal_plan_never_exceeds_its_element_capacity_budget() {
        let plan = HorizontalPlan::build(&Axis::new(1700, 1860), 1860, HORIZONTAL_PLAN_BYTES)
            .unwrap()
            .unwrap();
        assert!(
            plan_bytes(plan.columns.capacity(), plan.coefficients.capacity()).unwrap()
                <= HORIZONTAL_PLAN_BYTES
        );
        assert!(
            HorizontalPlan::build(&Axis::new(32768, 8192), 8192, HORIZONTAL_PLAN_BYTES)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn bayer_quantization_matches_bili_reference_for_every_phase_and_level() {
        const BAYER: [[i16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let mut pixels = (0..4)
            .flat_map(|_| (0..1024).map(|x| (x / 4) as u8))
            .collect::<Vec<_>>();
        pixels.extend_from_slice(&[13, 27, 247]);
        let source = GrayImage::from_raw(1024, 4, pixels).unwrap();
        for dither in [false, true] {
            let mut expected = source.clone();
            for (x, y, pixel) in expected.enumerate_pixels_mut() {
                let bias = if dither {
                    BAYER[(y % 4) as usize][(x % 4) as usize] - 8
                } else {
                    0
                };
                let adjusted = (i16::from(pixel[0]) + bias).clamp(0, 255) as u16;
                pixel[0] = (((adjusted + 8) / 17).min(15) * 17) as u8;
            }
            let mut actual = source.clone();
            quantize_gray(&mut actual, dither).unwrap();
            assert_eq!(actual.as_raw(), expected.as_raw());
        }
        quantize_gray(&mut GrayImage::new(0, 7), true).unwrap();
    }

    #[test]
    fn exact_conversion_matches_reference_at_byte_boundaries_and_special_values() {
        for value in [
            f32::NEG_INFINITY,
            -255.0,
            -0.0,
            0.0,
            f32::NAN,
            f32::INFINITY,
        ] {
            assert_eq!(nearest_u8(value), value.clamp(0.0, 255.0).round() as u8);
        }
        for byte in 0..256 {
            let value = byte as f32 + 0.5;
            for bits in [value.to_bits() - 1, value.to_bits(), value.to_bits() + 1] {
                let value = f32::from_bits(bits);
                assert_eq!(nearest_u8(value), value.clamp(0.0, 255.0).round() as u8);
            }
        }
    }

    #[test]
    fn raster_preparation_observes_the_decode_cancellation_scope() {
        let cancellation = crate::imaging::DecodeCancellation::new();
        cancellation.cancel();
        let error = crate::imaging::with_background_decode(Some(&cancellation), || {
            resize_gray(&GrayImage::new(3, 5), 7, 11)
        })
        .unwrap_err();
        assert!(crate::imaging::is_decode_cancelled(&error));
        let error = crate::imaging::with_background_decode(Some(&cancellation), || {
            quantize_gray(&mut GrayImage::new(3, 5), true)
        })
        .unwrap_err();
        assert!(crate::imaging::is_decode_cancelled(&error));
    }
}
