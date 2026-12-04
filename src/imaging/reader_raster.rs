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
pub(super) enum PostLuts {
    Uniform([u8; 256]),
    Bayer4(Box<[[u8; 256]; 16]>),
    Bayer8(Box<[[u8; 256]; 64]>),
}

impl PostLuts {
    /// Build fused contrast + quantization LUTs for every supported non-error-diffusion
    /// reader option set (legacy 4x4 Bayer, Bayer8, and uniform quantization).
    pub(super) fn for_options(options: &super::ImageOptions) -> Option<Self> {
        if options.hardware_dither {
            return None;
        }
        let contrast_lut = super::contrast_table(options.contrast);
        match options.spatial_dither {
            None => Some(Self::compose_legacy(&contrast_lut, options.dither)),
            Some(super::SpatialDither::Off) => {
                let mut table = [0_u8; 256];
                for v in 0..256 {
                    let c = u16::from(contrast_lut[v]);
                    table[v] = (((c + 8) / 17) * 17) as u8;
                }
                Some(Self::Uniform(table))
            }
            Some(super::SpatialDither::Bayer8) => {
                let mut tables = Box::new([[0_u8; 256]; 64]);
                for phase in 0..64 {
                    for v in 0..256 {
                        tables[phase][v] =
                            super::spatial_dither::BAYER8_TABLES[phase][usize::from(contrast_lut[v])];
                    }
                }
                Some(Self::Bayer8(tables))
            }
            Some(super::SpatialDither::FloydSteinberg) => None,
        }
    }

    fn compose_legacy(contrast_lut: &[u8; 256], dither: bool) -> Self {
        if dither {
            let mut tables = Box::new([[0_u8; 256]; 16]);
            for phase in 0..16 {
                for v in 0..256 {
                    tables[phase][v] = TONE_TABLES[phase][usize::from(contrast_lut[v])];
                }
            }
            Self::Bayer4(tables)
        } else {
            let mut uniform = [0_u8; 256];
            for v in 0..256 {
                uniform[v] = TONE_TABLES[16][usize::from(contrast_lut[v])];
            }
            Self::Uniform(uniform)
        }
    }

    #[inline]
    fn row_tables_8(&self, y: usize) -> [&[u8; 256]; 8] {
        match self {
            Self::Uniform(t) => [t, t, t, t, t, t, t, t],
            Self::Bayer4(tables) => {
                let b = (y & 3) * 4;
                [
                    &tables[b],
                    &tables[b + 1],
                    &tables[b + 2],
                    &tables[b + 3],
                    &tables[b],
                    &tables[b + 1],
                    &tables[b + 2],
                    &tables[b + 3],
                ]
            }
            Self::Bayer8(tables) => {
                let b = (y & 7) * 8;
                [
                    &tables[b],
                    &tables[b + 1],
                    &tables[b + 2],
                    &tables[b + 3],
                    &tables[b + 4],
                    &tables[b + 5],
                    &tables[b + 6],
                    &tables[b + 7],
                ]
            }
        }
    }

    fn apply_row(&self, y: usize, row: &mut [u8]) {
        const _: () = assert!(PIXEL_BLOCK % 8 == 0);
        match self {
            Self::Uniform(t) => {
                for v in row {
                    *v = t[usize::from(*v)];
                }
            }
            Self::Bayer4(_) | Self::Bayer8(_) => {
                let [t0, t1, t2, t3, t4, t5, t6, t7] = self.row_tables_8(y);
                let mut chunks = row.chunks_exact_mut(8);
                for oct in chunks.by_ref() {
                    oct[0] = t0[usize::from(oct[0])];
                    oct[1] = t1[usize::from(oct[1])];
                    oct[2] = t2[usize::from(oct[2])];
                    oct[3] = t3[usize::from(oct[3])];
                    oct[4] = t4[usize::from(oct[4])];
                    oct[5] = t5[usize::from(oct[5])];
                    oct[6] = t6[usize::from(oct[6])];
                    oct[7] = t7[usize::from(oct[7])];
                }
                let rem_tables = [t0, t1, t2, t3, t4, t5, t6, t7];
                for (i, v) in chunks.into_remainder().iter_mut().enumerate() {
                    *v = rem_tables[i][usize::from(*v)];
                }
            }
        }
    }
}

/// Zero-copy crop window within a source `GrayImage`, matching `crop_imm` clamping bit-for-bit.
#[derive(Clone, Copy)]
pub(super) struct SourceCrop {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl SourceCrop {
    fn full(source: &GrayImage) -> Self {
        let (width, height) = source.dimensions();
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }
}

/// Resize the already selected immutable grayscale crop inside its decode scope.
pub(super) fn resize_gray(source: &GrayImage, width: u32, height: u32) -> Result<GrayImage> {
    resize_region_with_plan_budget(
        source,
        SourceCrop::full(source),
        width,
        height,
        HORIZONTAL_PLAN_BYTES,
        None,
        None,
    )
}

pub(super) fn resize_cropped_gray_with_post(
    source: &GrayImage,
    crop: SourceCrop,
    width: u32,
    height: u32,
    post: Option<&PostLuts>,
) -> Result<GrayImage> {
    resize_region_with_plan_budget(source, crop, width, height, HORIZONTAL_PLAN_BYTES, None, post)
}

#[cfg(test)]
fn resize_with_plan_budget(
    source: &GrayImage,
    width: u32,
    height: u32,
    plan_budget: usize,
) -> Result<GrayImage> {
    resize_region_with_plan_budget(
        source,
        SourceCrop::full(source),
        width,
        height,
        plan_budget,
        None,
        None,
    )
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
        SourceCrop::full(source),
        width,
        height,
        HORIZONTAL_PLAN_BYTES,
        Some((left, top, region_width, region_height)),
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resize_cropped_region_gray_with_post(
    source: &GrayImage,
    crop: SourceCrop,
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
        crop,
        width,
        height,
        HORIZONTAL_PLAN_BYTES,
        Some((left, top, region_width, region_height)),
        post,
    )
}

fn quantize_weights_q8(weights: &[f32], out: &mut Vec<u16>) {
    out.clear();
    if weights.is_empty() {
        return;
    }
    let mut sum: i32 = 0;
    let mut max_idx = 0usize;
    let mut max_val = -1.0_f32;
    for (i, &w) in weights.iter().enumerate() {
        if w > max_val {
            max_val = w;
            max_idx = i;
        }
        let q = (w * 256.0_f32).round().clamp(0.0, 256.0) as i32;
        out.push(q as u16);
        sum += q;
    }
    let mut diff = 256 - sum;
    if diff != 0 {
        let adjusted = i32::from(out[max_idx]) + diff;
        if (0..=256).contains(&adjusted) {
            out[max_idx] = adjusted as u16;
            diff = 0;
        }
        let mut i = 0usize;
        while diff != 0 && i < out.len() {
            if diff > 0 && out[i] < 256 {
                out[i] += 1;
                diff -= 1;
            } else if diff < 0 && out[i] > 0 {
                out[i] -= 1;
                diff += 1;
            }
            i += 1;
        }
    }
}

fn trim_zero_weights_q8(mut first: usize, weights: &[u16]) -> (usize, &[u16]) {
    let mut start = 0;
    let mut end = weights.len();
    while end - start > 1 && weights[start] == 0 {
        start += 1;
        first += 1;
    }
    while end - start > 1 && weights[end - 1] == 0 {
        end -= 1;
    }
    (first, &weights[start..end])
}

enum HorizontalTriQ8 {
    Tri2 {
        first: Vec<u32>,
        w0: Vec<u16>,
        w1: Vec<u16>,
    },
    Tri3 {
        first: Vec<u32>,
        w0: Vec<u16>,
        w1: Vec<u16>,
        w2: Vec<u16>,
    },
    Tri4 {
        first: Vec<u32>,
        w0: Vec<u16>,
        w1: Vec<u16>,
        w2: Vec<u16>,
        w3: Vec<u16>,
    },
    General {
        first: Vec<u32>,
        offset: Vec<u32>,
        len: Vec<u16>,
        weights: Vec<u16>,
    },
}

impl HorizontalTriQ8 {
    fn from_plan(plan: &HorizontalPlan) -> Option<Self> {
        let count = plan.columns.len();
        if count == 0 || plan.columns.iter().any(|c| c.length == 0) {
            return None;
        }
        let mut first = Vec::with_capacity(count);
        let mut offset = Vec::with_capacity(count);
        let mut len = Vec::with_capacity(count);
        let mut weights = Vec::with_capacity(plan.coefficients.len());
        let mut q = Vec::new();
        let mut max_taps = 0usize;
        for column in &plan.columns {
            quantize_weights_q8(plan.weights(column), &mut q);
            let (trimmed_first, trimmed) = trim_zero_weights_q8(column.first, &q);
            max_taps = max_taps.max(trimmed.len());
            first.push(u32::try_from(trimmed_first).ok()?);
            offset.push(u32::try_from(weights.len()).ok()?);
            len.push(u16::try_from(trimmed.len()).ok()?);
            weights.extend_from_slice(trimmed);
        }
        if max_taps == 0 {
            return None;
        }
        if max_taps <= 2 {
            let mut w0 = Vec::with_capacity(count);
            let mut w1 = Vec::with_capacity(count);
            for (&off, &n) in offset.iter().zip(len.iter()) {
                let slice = &weights[off as usize..off as usize + n as usize];
                w0.push(slice[0]);
                w1.push(slice.get(1).copied().unwrap_or(0));
            }
            Some(Self::Tri2 { first, w0, w1 })
        } else if max_taps == 3 {
            let mut w0 = Vec::with_capacity(count);
            let mut w1 = Vec::with_capacity(count);
            let mut w2 = Vec::with_capacity(count);
            for (&off, &n) in offset.iter().zip(len.iter()) {
                let slice = &weights[off as usize..off as usize + n as usize];
                w0.push(slice[0]);
                w1.push(slice.get(1).copied().unwrap_or(0));
                w2.push(slice.get(2).copied().unwrap_or(0));
            }
            Some(Self::Tri3 { first, w0, w1, w2 })
        } else if max_taps == 4 {
            let mut w0 = Vec::with_capacity(count);
            let mut w1 = Vec::with_capacity(count);
            let mut w2 = Vec::with_capacity(count);
            let mut w3 = Vec::with_capacity(count);
            for (&off, &n) in offset.iter().zip(len.iter()) {
                let slice = &weights[off as usize..off as usize + n as usize];
                w0.push(slice[0]);
                w1.push(slice.get(1).copied().unwrap_or(0));
                w2.push(slice.get(2).copied().unwrap_or(0));
                w3.push(slice.get(3).copied().unwrap_or(0));
            }
            Some(Self::Tri4 {
                first,
                w0,
                w1,
                w2,
                w3,
            })
        } else {
            Some(Self::General {
                first,
                offset,
                len,
                weights,
            })
        }
    }
}

const PARALLEL_RESIZE_MIN_PIXELS: usize = 512 * 1024;

fn resize_region_with_plan_budget(
    source: &GrayImage,
    crop: SourceCrop,
    width: u32,
    height: u32,
    plan_budget: usize,
    region: Option<(f64, f64, f64, f64)>,
    post: Option<&PostLuts>,
) -> Result<GrayImage> {
    check_decode_cancelled()?;
    let (full_width, full_height) = source.dimensions();
    let (crop_x, crop_y, crop_w, crop_h) = (crop.x, crop.y, crop.width, crop.height);
    if full_width == 0
        || full_height == 0
        || crop_w == 0
        || crop_h == 0
        || width == 0
        || height == 0
        || crop_x.saturating_add(crop_w) > full_width
        || crop_y.saturating_add(crop_h) > full_height
    {
        return Ok(source.buffer_with_dimensions(width, height));
    }
    let full_stride = full_width as usize;
    let crop_x_usize = crop_x as usize;
    let crop_y_usize = crop_y as usize;
    if (crop_w, crop_h) == (width, height)
        && region.is_none_or(|r| r == (0.0, 0.0, f64::from(crop_w), f64::from(crop_h)))
    {
        let mut output = source.buffer_with_dimensions(width, height);
        let row_w = width as usize;
        let length = row_w * height as usize;
        let output_pixels: &mut [u8] = output.as_mut();
        let src_pixels = source.as_raw();
        if crop_x == 0 && crop_y == 0 && crop_w == full_width && post.is_none() {
            for first in (0..length).step_by(COPY_BLOCK_BYTES) {
                check_decode_cancelled()?;
                let end = (first + COPY_BLOCK_BYTES).min(length);
                output_pixels[first..end].copy_from_slice(&src_pixels[first..end]);
            }
        } else {
            for (y, dst_row) in output_pixels[..length].chunks_exact_mut(row_w).enumerate() {
                check_decode_cancelled()?;
                let src_start = (crop_y_usize + y) * full_stride + crop_x_usize;
                dst_row.copy_from_slice(&src_pixels[src_start..src_start + row_w]);
                if let Some(post) = post {
                    post.apply_row(y, dst_row);
                }
            }
        }
        check_decode_cancelled()?;
        return Ok(output);
    }

    let (left, top, rw, rh) = region.unwrap_or((0.0, 0.0, f64::from(crop_w), f64::from(crop_h)));
    let vertical = Axis::region(crop_h, height, top, rh);
    let horizontal = Axis::region(crop_w, width, left, rw);
    let plan = HorizontalPlan::build(&horizontal, width, plan_budget)?;
    let kernels = super::cover_kernels::available();
    let tri_q8 = if kernels.is_some() {
        plan.as_ref().and_then(HorizontalTriQ8::from_plan)
    } else {
        None
    };
    let crop_w_usize = crop_w as usize;
    let out_w_usize = width as usize;
    let mut output = source.buffer_with_dimensions(width, height);
    let pixels = source.as_raw();

    let render_band = |y_start: usize, band: &mut [u8]| -> Result<()> {
        let mut vertical_weights = Vec::new();
        if let (Some(kernels), Some(tri_q8)) = (kernels, &tri_q8) {
            let mut row_q8 = Vec::new();
            // Pad with 3 trailing 0 elements so 1..4-tap horizontal NEON loads stay in bounds.
            row_q8
                .try_reserve_exact(crop_w_usize + 3)
                .context("Reserve the reader's bounded Q8 Triangle row")?;
            row_q8.resize(crop_w_usize + 3, 0_u16);
            let mut vertical_weights_q8 = Vec::new();

            for (local_y, output_row) in band.chunks_exact_mut(out_w_usize).enumerate() {
                let y = y_start + local_y;
                check_decode_cancelled()?;
                let first = vertical.weights(y as u32, &mut vertical_weights)? as usize;
                if vertical_weights.is_empty() {
                    row_q8[..crop_w_usize].fill(0);
                } else {
                    quantize_weights_q8(&vertical_weights, &mut vertical_weights_q8);
                    let (v_first, v_weights) =
                        trim_zero_weights_q8(first, &vertical_weights_q8);
                    let base = (crop_y_usize + v_first) * full_stride + crop_x_usize;
                    let needed = (v_weights.len() - 1) * full_stride + crop_w_usize;
                    kernels.vert_q8_strided(
                        &mut row_q8[..crop_w_usize],
                        &pixels[base..base + needed],
                        full_stride,
                        v_weights,
                    );
                }
                let row_luts = post.map(|p| p.row_tables_8(y));
                for first_x in (0..output_row.len()).step_by(PIXEL_BLOCK) {
                    check_decode_cancelled()?;
                    let end_x = (first_x + PIXEL_BLOCK).min(output_row.len());
                    match tri_q8 {
                        HorizontalTriQ8::Tri2 { first, w0, w1 } => {
                            kernels.horiz_q8_tri2_lut8(
                                &mut output_row[first_x..end_x],
                                &row_q8,
                                &first[first_x..end_x],
                                &w0[first_x..end_x],
                                &w1[first_x..end_x],
                                row_luts,
                            );
                        }
                        HorizontalTriQ8::Tri3 { first, w0, w1, w2 } => {
                            kernels.horiz_q8_tri3_lut8(
                                &mut output_row[first_x..end_x],
                                &row_q8,
                                &first[first_x..end_x],
                                &w0[first_x..end_x],
                                &w1[first_x..end_x],
                                &w2[first_x..end_x],
                                row_luts,
                            );
                        }
                        HorizontalTriQ8::Tri4 {
                            first,
                            w0,
                            w1,
                            w2,
                            w3,
                        } => {
                            kernels.horiz_q8_tri4_lut8(
                                &mut output_row[first_x..end_x],
                                &row_q8,
                                &first[first_x..end_x],
                                &w0[first_x..end_x],
                                &w1[first_x..end_x],
                                &w2[first_x..end_x],
                                &w3[first_x..end_x],
                                row_luts,
                            );
                        }
                        HorizontalTriQ8::General {
                            first,
                            offset,
                            len,
                            weights,
                        } => {
                            kernels.horiz_q8_general_lut8(
                                &mut output_row[first_x..end_x],
                                &row_q8,
                                &first[first_x..end_x],
                                &offset[first_x..end_x],
                                &len[first_x..end_x],
                                weights,
                                row_luts,
                            );
                        }
                    }
                }
            }
            return Ok(());
        }

        let mut row = Vec::new();
        // Pad with 2 trailing 0.0f elements so 1..3-tap horizontal reads stay in bounds.
        row.try_reserve_exact(crop_w_usize + 2)
            .context("Reserve the reader's bounded Triangle row")?;
        row.resize(crop_w_usize + 2, 0.0_f32);
        let mut horizontal_weights = Vec::new();

        for (local_y, output_row) in band.chunks_exact_mut(out_w_usize).enumerate() {
            let y = y_start + local_y;
            check_decode_cancelled()?;
            let first = vertical.weights(y as u32, &mut vertical_weights)? as usize;
            // Accumulate contiguous source rows inside the crop window. Every output
            // component sees the exact same increasing-y f32 sequence as the reference.
            if let Some(kernels) = kernels {
                if vertical_weights.is_empty() {
                    row[..crop_w_usize].fill(0.0);
                } else {
                    let base = (crop_y_usize + first) * full_stride + crop_x_usize;
                    let needed = (vertical_weights.len() - 1) * full_stride + crop_w_usize;
                    kernels.accumulate_init_strided(
                        &mut row[..crop_w_usize],
                        &pixels[base..base + needed],
                        full_stride,
                        &vertical_weights,
                    )?;
                }
            } else {
                row[..crop_w_usize].fill(0.0);
                for (offset, weight) in vertical_weights.iter().enumerate() {
                    let start = (crop_y_usize + first + offset) * full_stride + crop_x_usize;
                    let source_row = &pixels[start..start + crop_w_usize];
                    for (values, source) in row[..crop_w_usize]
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
            if let Some(plan) = &plan {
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
        Ok(())
    };

    let total_pixels = out_w_usize.saturating_mul(height as usize);
    let work_ctx = super::decode_scheduler::current_work_context();
    let max_threads = if work_ctx.background { 2 } else { 4 };
    let threads = if total_pixels >= PARALLEL_RESIZE_MIN_PIXELS && height >= 64 {
        std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1)
            .clamp(1, max_threads)
    } else {
        1
    };

    if threads <= 1 {
        render_band(0, &mut output.as_mut()[..total_pixels])?;
    } else {
        let rows_per_band = (height as usize).div_ceil(threads);
        let band_bytes = rows_per_band * out_w_usize;
        let out_slice = &mut output.as_mut()[..total_pixels];
        let mut bands = out_slice.chunks_mut(band_bytes);
        let first_band = bands.next().expect("non-empty output has first band");
        let rest: Vec<(usize, &mut [u8])> = bands
            .enumerate()
            .map(|(i, slice)| ((i + 1) * rows_per_band, slice))
            .collect();
        std::thread::scope(|scope| -> Result<()> {
            let mut handles = Vec::with_capacity(rest.len());
            for (y_start, band_slice) in rest {
                let ctx = work_ctx.clone();
                let render_band = &render_band;
                handles.push(scope.spawn(move || {
                    super::decode_scheduler::with_work_context(ctx, || {
                        render_band(y_start, band_slice)
                    })
                }));
            }
            let first_result = render_band(0, first_band);
            let mut final_result = first_result;
            for handle in handles {
                let joined = handle
                    .join()
                    .map_err(|_| anyhow::anyhow!("Reader resize worker panicked"))?;
                if final_result.is_ok() {
                    final_result = joined;
                }
            }
            final_result
        })?;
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
    #[cfg(test)]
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

    #[test]
    fn zero_copy_crop_fused_bayer8_and_parallel_stripes_match_reference_bit_for_bit() {
        let source = GrayImage::from_fn(210, 290, |x, y| {
            Luma([((x * 13 + y * 29 + (x ^ y) * 3) & 255) as u8])
        });
        let crop = SourceCrop {
            x: 17,
            y: 23,
            width: 171,
            height: 243,
        };
        let cropped = image::imageops::crop_imm(&source, crop.x, crop.y, crop.width, crop.height)
            .to_image();
        for (spatial, dither, contrast) in [
            (Some(super::super::SpatialDither::Bayer8), true, 0),
            (Some(super::super::SpatialDither::Bayer8), true, 25),
            (Some(super::super::SpatialDither::Off), false, -20),
            (None, true, 15),
            (None, false, 0),
        ] {
            let options = super::super::ImageOptions {
                dither,
                spatial_dither: spatial,
                contrast,
                ..Default::default()
            };
            let post = PostLuts::for_options(&options).expect("fused LUT expected");
            for (tw, th) in [(257, 365), (121, 173)] {
                let actual =
                    resize_cropped_gray_with_post(&source, crop, tw, th, Some(&post)).unwrap();
                let mut expected = resize_gray(&cropped, tw, th).unwrap();
                super::super::apply_contrast(&mut expected, contrast);
                super::super::quantize_raster(
                    &mut expected,
                    &options,
                    super::super::RasterAlgorithm::BiliTriangle,
                )
                .unwrap();
                assert_eq!(actual, expected, "mismatch for {spatial:?} c={contrast} {tw}x{th}");
            }
        }

        // Exercise the parallel stripe path (>= 512K output pixels) against cropped single-band logic.
        let big_src = GrayImage::from_fn(640, 820, |x, y| {
            Luma([((x * 7 + y * 11) & 255) as u8])
        });
        let big_crop = SourceCrop {
            x: 12,
            y: 18,
            width: 616,
            height: 784,
        };
        let options = super::super::ImageOptions {
            dither: true,
            spatial_dither: Some(super::super::SpatialDither::Bayer8),
            contrast: 10,
            ..Default::default()
        };
        let post = PostLuts::for_options(&options).unwrap();
        let actual_big =
            resize_cropped_gray_with_post(&big_src, big_crop, 720, 920, Some(&post)).unwrap();
        let cropped_big =
            image::imageops::crop_imm(&big_src, big_crop.x, big_crop.y, big_crop.width, big_crop.height)
                .to_image();
        let mut expected_big = resize_gray(&cropped_big, 720, 920).unwrap();
        super::super::apply_contrast(&mut expected_big, 10);
        super::super::quantize_raster(
            &mut expected_big,
            &options,
            super::super::RasterAlgorithm::BiliTriangle,
        )
        .unwrap();
        assert_eq!(actual_big, expected_big);
    }

    #[test]
    fn q8_weight_quantization_sums_to_256_and_matches_triangle_within_one_lsb() {
        let mut q = Vec::new();
        for (src_len, dst_len) in [(1280u32, 1653u32), (1400, 1860), (2400, 1860), (17, 17), (100, 51)] {
            let axis = Axis::region(src_len, dst_len, 0.0, f64::from(src_len));
            let mut weights = Vec::new();
            for pos in 0..dst_len {
                axis.weights(pos, &mut weights).unwrap();
                quantize_weights_q8(&weights, &mut q);
                let sum: u32 = q.iter().map(|&v| u32::from(v)).sum();
                assert_eq!(sum, 256, "sum mismatch at {src_len}->{dst_len} pos={pos}: {q:?}");
                assert!(q.iter().all(|&v| v <= 256));
                // Verify max error against exact f32 Triangle across 0..=255 ramp
                for sample_base in [0u8, 63, 127, 191, 255] {
                    let f_val: f32 = weights
                        .iter()
                        .enumerate()
                        .map(|(i, &w)| f32::from(sample_base.saturating_add(i as u8 * 7)) * w)
                        .sum();
                    let q_val: u32 = q
                        .iter()
                        .enumerate()
                        .map(|(i, &w)| u32::from(sample_base.saturating_add(i as u8 * 7)) * u32::from(w))
                        .sum();
                    let f_u8 = nearest_u8(f_val);
                    let q_u8 = ((q_val + 128) >> 8) as u8;
                    assert!(
                        f_u8.abs_diff(q_u8) <= 1,
                        "Q8 diff too large: f={f_u8} q={q_u8}"
                    );
                }
            }
        }
    }

    #[test]
    fn horizontal_tri_q8_covers_all_tap_counts_and_matches_triangle_within_one_lsb() {
        let build = |src_w: u32, dst_w: u32| {
            let axis = Axis::region(src_w, dst_w, 0.0, f64::from(src_w));
            let plan = HorizontalPlan::build(&axis, dst_w, HORIZONTAL_PLAN_BYTES)
                .unwrap()
                .expect("plan fits in budget");
            HorizontalTriQ8::from_plan(&plan).expect("Q8 plan should cover every valid ratio")
        };

        assert!(matches!(build(1280, 1653), HorizontalTriQ8::Tri2 { .. }));
        assert!(matches!(
            build(1860, 1774),
            HorizontalTriQ8::Tri2 { .. } | HorizontalTriQ8::Tri3 { .. }
        ));
        assert!(matches!(build(2480, 1753), HorizontalTriQ8::Tri3 { .. }));
        assert!(matches!(build(2480, 1272), HorizontalTriQ8::Tri4 { .. }));
        assert!(matches!(build(3840, 800), HorizontalTriQ8::General { .. }));

        // Verify 2D Q8 evaluation (with zero-weight trimming) matches f32 Triangle within 1 LSB
        // across Tri2, Tri3, Tri4, and General downscale ratios.
        for (src_w, src_h, dst_w, dst_h) in [
            (128u32, 160u32, 165u32, 206u32), // Tri2 upscale
            (186, 260, 177, 248),             // slight downscale (trimmed to Tri2/Tri3)
            (248, 350, 175, 248),             // KSC 8.7MP ratio -> Tri4
            (248, 350, 127, 180),             // KPW6 8.7MP ratio -> General (5-tap)
            (384, 240, 80, 50),               // high downscale -> General (10+-tap)
        ] {
            let src = GrayImage::from_fn(src_w, src_h, |x, y| {
                Luma([((x * 19 + y * 31 + (x ^ y) * 7) & 255) as u8])
            });
            let expected = resize_gray(&src, dst_w, dst_h).unwrap();
            let v_axis = Axis::region(src_h, dst_h, 0.0, f64::from(src_h));
            let h_axis = Axis::region(src_w, dst_w, 0.0, f64::from(src_w));
            let plan = HorizontalPlan::build(&h_axis, dst_w, HORIZONTAL_PLAN_BYTES)
                .unwrap()
                .unwrap();
            let tri_q8 = HorizontalTriQ8::from_plan(&plan).unwrap();

            let sw = src_w as usize;
            let dw = dst_w as usize;
            let mut row_q8 = vec![0u16; sw + 3];
            let mut vw = Vec::new();
            let mut vq = Vec::new();
            let mut max_diff = 0u8;
            for y in 0..dst_h {
                let first = v_axis.weights(y, &mut vw).unwrap() as usize;
                quantize_weights_q8(&vw, &mut vq);
                let (v_first, v_weights) = trim_zero_weights_q8(first, &vq);
                for x in 0..sw {
                    let mut acc = 0u32;
                    for (t, &w) in v_weights.iter().enumerate() {
                        acc += u32::from(src.as_raw()[(v_first + t) * sw + x]) * u32::from(w);
                    }
                    row_q8[x] = acc as u16;
                }
                for x in 0..dw {
                    let acc: u32 = match &tri_q8 {
                        HorizontalTriQ8::Tri2 { first, w0, w1 } => {
                            let f = first[x] as usize;
                            u32::from(row_q8[f]) * u32::from(w0[x])
                                + u32::from(row_q8[f + 1]) * u32::from(w1[x])
                        }
                        HorizontalTriQ8::Tri3 { first, w0, w1, w2 } => {
                            let f = first[x] as usize;
                            u32::from(row_q8[f]) * u32::from(w0[x])
                                + u32::from(row_q8[f + 1]) * u32::from(w1[x])
                                + u32::from(row_q8[f + 2]) * u32::from(w2[x])
                        }
                        HorizontalTriQ8::Tri4 {
                            first,
                            w0,
                            w1,
                            w2,
                            w3,
                        } => {
                            let f = first[x] as usize;
                            u32::from(row_q8[f]) * u32::from(w0[x])
                                + u32::from(row_q8[f + 1]) * u32::from(w1[x])
                                + u32::from(row_q8[f + 2]) * u32::from(w2[x])
                                + u32::from(row_q8[f + 3]) * u32::from(w3[x])
                        }
                        HorizontalTriQ8::General {
                            first,
                            offset,
                            len,
                            weights,
                        } => {
                            let f = first[x] as usize;
                            let off = offset[x] as usize;
                            let n = len[x] as usize;
                            assert!(f + n <= sw, "general tap out of bounds");
                            (0..n)
                                .map(|t| u32::from(row_q8[f + t]) * u32::from(weights[off + t]))
                                .sum()
                        }
                    };
                    let got = ((acc + 32768) >> 16) as u8;
                    let exp = expected.as_raw()[y as usize * dw + x];
                    max_diff = max_diff.max(got.abs_diff(exp));
                }
            }
            assert!(
                max_diff <= 1,
                "Q8 mismatch for {src_w}x{src_h}->{dst_w}x{dst_h}: max_diff={max_diff}"
            );
        }
    }
}
