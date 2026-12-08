//! Worker-prepared Slint pixels with bounded reuse of immutable grayscale inputs.
//!
//! `SharedPixelBuffer` uses atomic reference counting and can cross the worker
//! channel. `Image` is constructed only when publishing on the UI thread, which
//! does not expand grayscale pixels or copy the shared RGB payload.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use image::GrayImage;
use serde::Serialize;
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

/// This budget covers retained RGB pixel payloads, not allocator bookkeeping,
/// grayscale inputs, active UI images, or in-flight worker output buffers.
const MAX_PREPARED_BYTES: usize = 12 * 1024 * 1024;
const MAX_PREPARED_ENTRIES: usize = 16;

static PREPARED: OnceLock<Mutex<PreparedCache>> = OnceLock::new();
pub(super) const MAX_NEXT_FRAME_BYTES: usize = 32 * 1024 * 1024;
static NEXT_FRAME: OnceLock<Arc<Mutex<NextFrameState>>> = OnceLock::new();

#[derive(Debug, Default)]
struct NextFrameState {
    bytes: usize,
    peak_bytes: usize,
    reservations: usize,
}

/// A separate BiliComics-style single ready-frame payload. This does not change
/// either existing 12 MiB LRU, and its pixels are counted explicitly as a new
/// budget rather than being hidden as ordinary cache ownership.
#[derive(Debug)]
pub(super) struct PreparedReservation {
    state: Arc<Mutex<NextFrameState>>,
    bytes: usize,
}

impl Drop for PreparedReservation {
    fn drop(&mut self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.bytes = state.bytes.saturating_sub(self.bytes);
        state.reservations = state.reservations.saturating_sub(1);
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(super) struct NextFrameStats {
    pub(super) budget_bytes: usize,
    pub(super) bytes: usize,
    pub(super) peak_bytes: usize,
    pub(super) reservations: usize,
}

fn next_frame_state() -> &'static Arc<Mutex<NextFrameState>> {
    NEXT_FRAME.get_or_init(|| Arc::new(Mutex::new(NextFrameState::default())))
}

fn reserve_with_state(
    state: &Arc<Mutex<NextFrameState>>,
    bytes: usize,
) -> Option<PreparedReservation> {
    if bytes == 0 || bytes > MAX_NEXT_FRAME_BYTES {
        return None;
    }
    let mut usage = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if usage.reservations != 0 {
        return None;
    }
    usage.bytes = bytes;
    usage.peak_bytes = usage.peak_bytes.max(bytes);
    usage.reservations = 1;
    Some(PreparedReservation {
        state: state.clone(),
        bytes,
    })
}

pub(super) fn reserve_next_frame(bytes: usize) -> Option<PreparedReservation> {
    reserve_with_state(next_frame_state(), bytes)
}

pub(super) fn next_frame_stats() -> NextFrameStats {
    let usage = next_frame_state()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    NextFrameStats {
        budget_bytes: MAX_NEXT_FRAME_BYTES,
        bytes: usage.bytes,
        peak_bytes: usage.peak_bytes,
        reservations: usage.reservations,
    }
}

#[cfg(all(feature = "kindle", target_os = "linux"))]
type RgbStorage = slint_backend_kindle::PreparedPixels;
#[cfg(not(all(feature = "kindle", target_os = "linux")))]
type RgbStorage = SharedPixelBuffer<Rgb8Pixel>;

#[inline]
fn wrap_rgb(pixels: SharedPixelBuffer<Rgb8Pixel>) -> RgbStorage {
    #[cfg(all(feature = "kindle", target_os = "linux"))]
    {
        slint_backend_kindle::PreparedPixels::from_rgb_buffer(pixels)
    }
    #[cfg(not(all(feature = "kindle", target_os = "linux")))]
    {
        pixels
    }
}

#[inline]
fn rgb_as_bytes(rgb: &RgbStorage) -> &[u8] {
    #[cfg(all(feature = "kindle", target_os = "linux"))]
    {
        rgb.as_rgb_bytes()
    }
    #[cfg(not(all(feature = "kindle", target_os = "linux")))]
    {
        rgb.as_bytes()
    }
}

#[inline]
fn rgb_byte_len(rgb: &RgbStorage) -> usize {
    #[cfg(all(feature = "kindle", target_os = "linux"))]
    {
        rgb.byte_len()
    }
    #[cfg(not(all(feature = "kindle", target_os = "linux")))]
    {
        rgb.as_bytes().len()
    }
}

#[inline]
fn rgb_into_image(rgb: RgbStorage) -> Image {
    #[cfg(all(feature = "kindle", target_os = "linux"))]
    {
        rgb.into_image()
    }
    #[cfg(not(all(feature = "kindle", target_os = "linux")))]
    {
        Image::from_rgb8(rgb)
    }
}

/// Ready-to-publish, immutable reader/cover pixels. Cloning shares the allocation.
#[derive(Clone, Debug)]
pub(super) struct PreparedPixels {
    payload: PreparedPayload,
    fast_ready: bool,
}

#[derive(Clone, Debug)]
enum PreparedPayload {
    Rgb(RgbStorage),
    /// Unexpanded Gray8 frame for the direct `/dev/fb0` reader fast path.
    /// Lazily converts to RGB8 only if Slint renders a menu, modal, or snapshot.
    Gray(Arc<GrayImage>),
}

impl PreparedPixels {
    pub(super) fn from_direct_gray(image: Arc<GrayImage>) -> Self {
        Self {
            payload: PreparedPayload::Gray(image),
            fast_ready: false,
        }
    }

    pub(super) fn is_fast_ready(&self) -> bool {
        self.fast_ready
    }

    pub(super) fn direct_gray(&self) -> Option<&Arc<GrayImage>> {
        match &self.payload {
            PreparedPayload::Gray(gray) => Some(gray),
            PreparedPayload::Rgb(_) => None,
        }
    }

    pub(super) fn width(&self) -> u32 {
        match &self.payload {
            PreparedPayload::Rgb(pixels) => pixels.width(),
            PreparedPayload::Gray(gray) => gray.width(),
        }
    }

    pub(super) fn height(&self) -> u32 {
        match &self.payload {
            PreparedPayload::Rgb(pixels) => pixels.height(),
            PreparedPayload::Gray(gray) => gray.height(),
        }
    }

    #[cfg(test)]
    pub(super) fn as_bytes(&self) -> &[u8] {
        match &self.payload {
            PreparedPayload::Rgb(pixels) => rgb_as_bytes(pixels),
            PreparedPayload::Gray(gray) => gray.as_raw(),
        }
    }

    /// Call on the UI thread. Slint takes ownership of the already shared pixels.
    pub(super) fn into_image(self) -> Image {
        match self.payload {
            PreparedPayload::Rgb(pixels) => rgb_into_image(pixels),
            PreparedPayload::Gray(gray) => {
                let expanded = Self::from_grayscale(&gray);
                let PreparedPayload::Rgb(pixels) = expanded.payload else {
                    unreachable!();
                };
                rgb_into_image(pixels)
            }
        }
    }

    /// Publish a binary fast-mode frame without altering shared source pixels.
    pub(super) fn into_fast_image(self) -> Image {
        if self.fast_ready {
            return self.into_image();
        }
        const BAYER: [[u16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let width = self.width() as usize;
        let height = self.height();
        let mut preview = SharedPixelBuffer::<Rgb8Pixel>::new(self.width(), height);
        match self.payload {
            PreparedPayload::Rgb(pixels) => {
                for (index, (output, input)) in preview
                    .make_mut_bytes()
                    .chunks_exact_mut(3)
                    .zip(rgb_as_bytes(&pixels).chunks_exact(3))
                    .enumerate()
                {
                    let threshold = (BAYER[(index / width) % 4][index % 4] * 256 + 128) / 16;
                    output.fill(if u16::from(input[0]) > threshold {
                        255
                    } else {
                        0
                    });
                }
            }
            PreparedPayload::Gray(gray) => {
                let height = height as usize;
                let length = width * height;
                if width > 0 && height > 0 {
                    for (y, (source_row, output_row)) in gray.as_raw()[..length]
                        .chunks_exact(width)
                        .zip(preview.make_mut_bytes().chunks_exact_mut(width * 3))
                        .enumerate()
                    {
                        let thresholds = bayer4_row_thresholds(y, width);
                        crate::imaging::bayer4_threshold_rgb8(output_row, source_row, &thresholds);
                    }
                }
            }
        }
        Image::from_rgb8(preview)
    }

    pub(super) fn from_grayscale(image: &GrayImage) -> Self {
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(image.width(), image.height());
        let length = image.width() as usize * image.height() as usize;
        crate::imaging::expand_gray8_to_rgb8(pixels.make_mut_bytes(), &image.as_raw()[..length]);
        Self {
            payload: PreparedPayload::Rgb(wrap_rgb(pixels)),
            fast_ready: false,
        }
    }

    pub(super) fn byte_len(&self) -> usize {
        match &self.payload {
            PreparedPayload::Rgb(pixels) => rgb_byte_len(pixels),
            PreparedPayload::Gray(gray) => gray.as_raw().len(),
        }
    }

    /// Compare the immutable shared payload, rather than equal pixel contents.
    #[cfg(test)]
    pub(super) fn same_allocation(&self, other: &Self) -> bool {
        self.allocation_key() == other.allocation_key()
    }

    fn allocation_key(&self) -> (usize, usize) {
        match &self.payload {
            PreparedPayload::Rgb(pixels) => {
                let bytes = rgb_as_bytes(pixels);
                (bytes.as_ptr() as usize, bytes.len())
            }
            PreparedPayload::Gray(gray) => {
                let bytes = gray.as_raw();
                (bytes.as_ptr() as usize, bytes.len())
            }
        }
    }
}

/// Count each live shared RGB payload once, including clones in one frame.
/// Saturation makes an impossible aggregate fail the ordinary slot admission.
pub(super) fn unique_prepared_bytes(pixels: &[&PreparedPixels]) -> usize {
    let mut allocations = HashSet::new();
    let mut bytes = 0_usize;
    for pixels in pixels {
        if allocations.insert(pixels.allocation_key()) {
            bytes = bytes.saturating_add(pixels.byte_len());
        }
    }
    bytes
}

struct PreparedEntry {
    source: Weak<GrayImage>,
    pixels: PreparedPixels,
    access: u64,
}

struct PreparedCache {
    entries: HashMap<usize, PreparedEntry>,
    bytes: usize,
    access: u64,
    byte_limit: usize,
    entry_limit: usize,
}

impl PreparedCache {
    fn new(byte_limit: usize, entry_limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            access: 0,
            byte_limit,
            entry_limit,
        }
    }

    fn remove(&mut self, identity: usize) {
        if let Some(entry) = self.entries.remove(&identity) {
            self.bytes -= entry.pixels.byte_len();
        }
    }

    fn remove_expired(&mut self) {
        let bytes = &mut self.bytes;
        self.entries.retain(|_, entry| {
            if entry.source.strong_count() == 0 {
                *bytes -= entry.pixels.byte_len();
                false
            } else {
                true
            }
        });
    }

    fn lookup(&mut self, image: &Arc<GrayImage>) -> Option<PreparedPixels> {
        self.remove_expired();
        let identity = Arc::as_ptr(image) as usize;
        let entry = self.entries.get(&identity)?;
        // An address alone is not an image identity. A successful Weak upgrade
        // and Arc comparison also reject expired inputs and replaced buffers.
        if !entry
            .source
            .upgrade()
            .is_some_and(|source| Arc::ptr_eq(&source, image))
        {
            self.remove(identity);
            return None;
        }
        self.access = self.access.saturating_add(1);
        let entry = self.entries.get_mut(&identity)?;
        entry.access = self.access;
        Some(entry.pixels.clone())
    }

    fn remember(&mut self, image: &Arc<GrayImage>, pixels: PreparedPixels) {
        self.remove_expired();
        let identity = Arc::as_ptr(image) as usize;
        self.remove(identity);
        let bytes = pixels.byte_len();
        if bytes == 0 || bytes > self.byte_limit || self.entry_limit == 0 {
            return;
        }
        while bytes > self.byte_limit - self.bytes || self.entries.len() >= self.entry_limit {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.access)
                .map(|(identity, _)| *identity)
            else {
                break;
            };
            self.remove(oldest);
        }
        self.access = self.access.saturating_add(1);
        self.bytes += bytes;
        self.entries.insert(
            identity,
            PreparedEntry {
                source: Arc::downgrade(image),
                pixels,
                access: self.access,
            },
        );
    }
}

/// Call from a background worker after rendering. Warm calls clone only a shared
/// buffer; a miss expands the grayscale output before it reaches the UI thread.
pub(super) fn prepare(image: Arc<GrayImage>) -> PreparedPixels {
    let cache = PREPARED
        .get_or_init(|| Mutex::new(PreparedCache::new(MAX_PREPARED_BYTES, MAX_PREPARED_ENTRIES)));
    prepare_with_cache(cache, image)
}

/// Reader workers retain BiliComics' cooperative raster boundaries while
/// expanding the already quantized grayscale frame into Slint's shared RGB.
pub(super) fn prepare_cancellable(image: Arc<GrayImage>) -> anyhow::Result<PreparedPixels> {
    crate::imaging::check_decode_cancelled()?;
    let cache = PREPARED
        .get_or_init(|| Mutex::new(PreparedCache::new(MAX_PREPARED_BYTES, MAX_PREPARED_ENTRIES)));
    if let Some(prepared) = cache
        .lock()
        .expect("Prepared pixel cache lock")
        .lookup(&image)
    {
        return Ok(prepared);
    }
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(image.width(), image.height());
    let length = image.width() as usize * image.height() as usize;
    let output = pixels.make_mut_bytes();
    for (block, values) in image.as_raw()[..length].chunks(16384).enumerate() {
        crate::imaging::check_decode_cancelled()?;
        let first = block * 16384 * 3;
        crate::imaging::expand_gray8_to_rgb8(&mut output[first..first + values.len() * 3], values);
    }
    crate::imaging::check_decode_cancelled()?;
    let prepared = PreparedPixels {
        payload: PreparedPayload::Rgb(wrap_rgb(pixels)),
        fast_ready: false,
    };
    let mut state = cache.lock().expect("Prepared pixel cache lock");
    if let Some(existing) = state.lookup(&image) {
        return Ok(existing);
    }
    state.remember(&image, prepared.clone());
    Ok(prepared)
}

/// Bayer 4x4 thresholds: `(rank * 256 + 128) / 16 == rank * 16 + 8`, each in `[8, 248]`.
const BAYER4_THRESHOLDS: [[u8; 4]; 4] = [
    [8, 136, 40, 168],
    [200, 72, 232, 104],
    [56, 184, 24, 152],
    [248, 120, 216, 88],
];

/// Phase-aligned 4-column thresholds for row `y`, preserving the established
/// linear-index Bayer phase even for widths not divisible by four.
#[inline]
fn bayer4_row_thresholds(y: usize, width: usize) -> [u8; 4] {
    let base = BAYER4_THRESHOLDS[y & 3];
    let phase = (y * width) & 3;
    [
        base[phase],
        base[(phase + 1) & 3],
        base[(phase + 2) & 3],
        base[(phase + 3) & 3],
    ]
}

/// Prepare a direct `/dev/fb0` Gray8 frame on the worker thread.
/// In Normal/Kindle/HighQuality modes this keeps the shared grayscale image zero-copy;
/// in Fast mode it produces a binary 0/255 Gray8 frame via NEON Bayer4 thresholding
/// without expanding to 3x-larger RGB8.
pub(super) fn prepare_direct_gray_cancellable(
    image: Arc<GrayImage>,
    fast: bool,
) -> anyhow::Result<PreparedPixels> {
    if !fast {
        return Ok(PreparedPixels::from_direct_gray(image));
    }
    crate::imaging::check_decode_cancelled()?;
    let width = image.width() as usize;
    let height = image.height() as usize;
    let length = width * height;
    let mut output = GrayImage::new(image.width(), image.height());
    if width > 0 && height > 0 {
        for (y, (source_row, output_row)) in image.as_raw()[..length]
            .chunks_exact(width)
            .zip(output.as_mut()[..length].chunks_exact_mut(width))
            .enumerate()
        {
            if y & 31 == 0 {
                crate::imaging::check_decode_cancelled()?;
            }
            let thresholds = bayer4_row_thresholds(y, width);
            crate::imaging::bayer4_threshold_gray8(output_row, source_row, &thresholds);
        }
    }
    crate::imaging::check_decode_cancelled()?;
    Ok(PreparedPixels {
        payload: PreparedPayload::Gray(Arc::new(output)),
        fast_ready: true,
    })
}

/// Prepare the complete Fast payload on its image worker, including read-ahead.
/// The source stays immutable, and the grayscale RGB cache retains only its
/// original representation. The private next-frame slot owns this binary RGB.
pub(super) fn prepare_reader_cancellable(
    image: Arc<GrayImage>,
    fast: bool,
) -> anyhow::Result<PreparedPixels> {
    if !fast {
        return prepare_cancellable(image);
    }
    crate::imaging::check_decode_cancelled()?;
    let width = image.width() as usize;
    let height = image.height() as usize;
    let length = width * height;
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(image.width(), image.height());
    if width > 0 && height > 0 {
        for (y, (source_row, output_row)) in image.as_raw()[..length]
            .chunks_exact(width)
            .zip(pixels.make_mut_bytes().chunks_exact_mut(width * 3))
            .enumerate()
        {
            if y & 31 == 0 {
                crate::imaging::check_decode_cancelled()?;
            }
            let thresholds = bayer4_row_thresholds(y, width);
            crate::imaging::bayer4_threshold_rgb8(output_row, source_row, &thresholds);
        }
    }
    crate::imaging::check_decode_cancelled()?;
    Ok(PreparedPixels {
        payload: PreparedPayload::Rgb(wrap_rgb(pixels)),
        fast_ready: true,
    })
}

fn prepare_with_cache(cache: &Mutex<PreparedCache>, image: Arc<GrayImage>) -> PreparedPixels {
    if let Some(prepared) = cache
        .lock()
        .expect("Prepared pixel cache lock")
        .lookup(&image)
    {
        return prepared;
    }
    // Keep conversion outside the cache lock, so another ready worker is not
    // delayed by an unrelated large image. Workers never mutate cached pixels.
    let prepared = PreparedPixels::from_grayscale(&image);
    let mut cache = cache.lock().expect("Prepared pixel cache lock");
    if let Some(existing) = cache.lookup(&image) {
        return existing;
    }
    cache.remember(&image, prepared.clone());
    prepared
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(values: &[u8]) -> Arc<GrayImage> {
        Arc::new(GrayImage::from_raw(values.len() as u32, 1, values.to_vec()).unwrap())
    }

    fn address(pixels: &PreparedPixels) -> *const Rgb8Pixel {
        match &pixels.payload {
            PreparedPayload::Rgb(pixels) => rgb_as_bytes(pixels).as_ptr().cast(),
            PreparedPayload::Gray(gray) => gray.as_raw().as_ptr().cast(),
        }
    }

    #[test]
    fn worker_pixels_are_send_and_sync() {
        fn require_send_sync<T: Send + Sync>() {}
        require_send_sync::<PreparedPixels>();
        require_send_sync::<PreparedReservation>();
    }

    #[test]
    fn worker_fast_pixels_match_legacy_output_and_publish_without_copying() {
        for (width, height) in [(0, 0), (1, 11), (3, 9), (257, 17), (930, 23), (1860, 13)] {
            let source = Arc::new(GrayImage::from_fn(width, height, |x, y| {
                image::Luma([((x * 29 + y * 43) % 256) as u8])
            }));
            let legacy = PreparedPixels::from_grayscale(&source).into_fast_image().to_rgb8().unwrap();
            let prepared = prepare_reader_cancellable(source.clone(), true).unwrap();
            let allocation = prepared.as_bytes().as_ptr();
            let actual = prepared.into_fast_image().to_rgb8().unwrap();
            assert_eq!(actual.as_bytes(), legacy.as_bytes());
            assert_eq!(actual.as_bytes().as_ptr(), allocation);
            assert!(actual.as_bytes().iter().all(|value| matches!(*value, 0 | 255)));
            for (x, y, pixel) in source.enumerate_pixels() {
                assert_eq!(pixel.0[0], ((x * 29 + y * 43) % 256) as u8);
            }
        }
    }

    #[test]
    fn fast_preparation_does_not_replace_cached_grayscale_pixels() {
        let source = input(&[17, 77, 136, 204]);
        let original = prepare_reader_cancellable(source.clone(), false).unwrap();
        let binary = prepare_reader_cancellable(source.clone(), true).unwrap();
        let restored = prepare_reader_cancellable(source, false).unwrap();
        assert!(original.same_allocation(&restored));
        assert_eq!(original.as_bytes(), &[17, 17, 17, 77, 77, 77, 136, 136, 136, 204, 204, 204]);
        assert_ne!(binary.as_bytes(), restored.as_bytes());
    }

    #[test]
    fn direct_gray_fast_matches_legacy_output_and_stays_gray8() {
        for (width, height) in [(0, 0), (1, 11), (3, 9), (257, 17), (930, 23), (1860, 13)] {
            let source = Arc::new(GrayImage::from_fn(width, height, |x, y| {
                image::Luma([((x * 29 + y * 43) % 256) as u8])
            }));
            let legacy = PreparedPixels::from_grayscale(&source)
                .into_fast_image()
                .to_rgb8()
                .unwrap();
            let direct = prepare_direct_gray_cancellable(source.clone(), true).unwrap();
            assert!(direct.is_fast_ready());
            assert!(direct.direct_gray().is_some());
            assert_eq!(direct.byte_len(), width as usize * height as usize);
            assert!(direct.as_bytes().iter().all(|v| matches!(*v, 0 | 255)));
            let materialized = direct.clone().into_fast_image().to_rgb8().unwrap();
            assert_eq!(materialized.as_bytes(), legacy.as_bytes());
            let direct_rgb = direct.into_image().to_rgb8().unwrap();
            assert_eq!(direct_rgb.as_bytes(), legacy.as_bytes());
            for (x, y, pixel) in source.enumerate_pixels() {
                assert_eq!(pixel.0[0], ((x * 29 + y * 43) % 256) as u8);
            }
        }
    }

    #[test]
    fn cancelled_fast_preparation_stays_inside_the_reader_cancellation_scope() {
        let source = input(&[77, 136]);
        let cancelled = crate::imaging::DecodeCancellation::new();
        cancelled.cancel();
        let error = crate::imaging::with_background_decode(Some(&cancelled), || {
            prepare_reader_cancellable(source.clone(), true)
        }).unwrap_err();
        assert!(crate::imaging::is_decode_cancelled(&error));
        let direct_error = crate::imaging::with_background_decode(Some(&cancelled), || {
            prepare_direct_gray_cancellable(source.clone(), true)
        }).unwrap_err();
        assert!(crate::imaging::is_decode_cancelled(&direct_error));
        assert_eq!(source.as_raw(), &[77, 136]);
    }

    #[test]
    fn next_frame_reservation_covers_scribe_and_releases_on_drop() {
        let state = Arc::new(Mutex::new(NextFrameState::default()));
        let scribe_rgb = 1_860 * 2_480 * 3;
        assert!(scribe_rgb > MAX_PREPARED_BYTES);
        let reservation = reserve_with_state(&state, scribe_rgb).unwrap();
        assert_eq!(state.lock().unwrap().bytes, scribe_rgb);
        assert!(reserve_with_state(&state, 1).is_none());
        drop(reservation);
        assert_eq!(state.lock().unwrap().bytes, 0);
        assert_eq!(state.lock().unwrap().reservations, 0);
        assert!(reserve_with_state(&state, MAX_NEXT_FRAME_BYTES + 1).is_none());
        let reservation = reserve_with_state(&state, MAX_NEXT_FRAME_BYTES).unwrap();
        assert_eq!(state.lock().unwrap().peak_bytes, MAX_NEXT_FRAME_BYTES);
        drop(reservation);
        assert_eq!(state.lock().unwrap().bytes, 0);
    }

    #[test]
    fn unique_rgb_payload_bytes_count_shared_clones_once() {
        let pixels =
            PreparedPixels::from_grayscale(&GrayImage::from_raw(3, 1, vec![17, 68, 255]).unwrap());
        let first_clone = pixels.clone();
        let second_clone = first_clone.clone();
        assert!(pixels.same_allocation(&first_clone));
        assert!(first_clone.same_allocation(&second_clone));
        assert_eq!(
            unique_prepared_bytes(&[&pixels, &first_clone, &second_clone]),
            9
        );
        assert_eq!(unique_prepared_bytes(&[]), 0);
    }

    #[test]
    fn unique_rgb_payload_bytes_count_equal_but_distinct_allocations() {
        let image = GrayImage::from_raw(3, 1, vec![17, 68, 255]).unwrap();
        let first = PreparedPixels::from_grayscale(&image);
        let second = PreparedPixels::from_grayscale(&image);
        let second_clone = second.clone();
        assert_eq!(first.as_bytes(), second.as_bytes());
        assert!(!first.same_allocation(&second));
        assert!(second.same_allocation(&second_clone));
        assert_eq!(unique_prepared_bytes(&[&first, &second, &second_clone]), 18);
    }

    #[test]
    fn next_frame_reservation_counts_scribe_rgb_and_gray_payloads_together() {
        let state = Arc::new(Mutex::new(NextFrameState::default()));
        let image = GrayImage::from_pixel(1_860, 2_480, image::Luma([68]));
        let pixels = PreparedPixels::from_grayscale(&image);
        let shared_pixels = pixels.clone();
        let retained_bytes = unique_prepared_bytes(&[&pixels, &shared_pixels])
            .checked_add(image.as_raw().capacity())
            .unwrap();
        assert_eq!(retained_bytes, 1_860 * 2_480 * 4);
        assert!(retained_bytes > MAX_PREPARED_BYTES);
        assert!(retained_bytes < MAX_NEXT_FRAME_BYTES);
        let reservation = reserve_with_state(&state, retained_bytes).unwrap();
        assert_eq!(state.lock().unwrap().bytes, retained_bytes);
        assert!(reserve_with_state(&state, retained_bytes).is_none());
        drop(reservation);
        assert_eq!(state.lock().unwrap().bytes, 0);
        assert_eq!(state.lock().unwrap().reservations, 0);
        assert!(retained_bytes * 2 > MAX_NEXT_FRAME_BYTES);
        assert!(reserve_with_state(&state, retained_bytes * 2).is_none());
        assert_eq!(state.lock().unwrap().bytes, 0);
        let reservation = reserve_with_state(&state, retained_bytes).unwrap();
        assert_eq!(state.lock().unwrap().peak_bytes, retained_bytes);
        drop(reservation);
        assert_eq!(state.lock().unwrap().bytes, 0);
    }

    #[test]
    fn cancellable_reader_pixels_match_the_existing_expansion() {
        let source = Arc::new(GrayImage::from_raw(2, 2, vec![0, 68, 127, 255, 13, 27]).unwrap());
        let expected = PreparedPixels::from_grayscale(&source);
        let actual = prepare_cancellable(source).unwrap();
        assert_eq!(actual.width(), expected.width());
        assert_eq!(actual.height(), expected.height());
        assert_eq!(actual.as_bytes(), expected.as_bytes());
    }

    #[test]
    fn grayscale_expansion_preserves_dimensions_and_pixel_values() {
        let pixels = PreparedPixels::from_grayscale(
            &GrayImage::from_raw(2, 2, vec![0, 68, 127, 255]).unwrap(),
        );
        assert_eq!((pixels.width(), pixels.height()), (2, 2));
        assert_eq!(
            pixels.as_bytes(),
            [0, 0, 0, 68, 68, 68, 127, 127, 127, 255, 255, 255]
        );
    }

    #[test]
    fn direct_gray_retains_gray_buffer_and_materializes_rgb_lazily() {
        let source = Arc::new(GrayImage::from_raw(2, 2, vec![0, 68, 127, 255]).unwrap());
        let direct = PreparedPixels::from_direct_gray(source.clone());
        assert!(Arc::ptr_eq(direct.direct_gray().unwrap(), &source));
        assert_eq!((direct.width(), direct.height()), (2, 2));
        assert_eq!(direct.as_bytes(), &[0, 68, 127, 255]);
        let expected = PreparedPixels::from_grayscale(&source).into_image();
        let actual = direct.into_image();
        assert_eq!(actual.size(), expected.size());
        assert_eq!(
            actual.to_rgb8().unwrap().as_bytes(),
            expected.to_rgb8().unwrap().as_bytes()
        );
    }

    #[test]
    fn preparing_the_same_immutable_input_reuses_the_rgb_allocation() {
        let cache = Mutex::new(PreparedCache::new(24, 2));
        let source = input(&[17, 200]);
        let first = prepare_with_cache(&cache, source.clone());
        let second = prepare_with_cache(&cache, source);
        assert_eq!(address(&first), address(&second));
        assert_eq!(cache.lock().unwrap().bytes, 6);
    }

    #[test]
    fn distinct_inputs_do_not_share_pixels_even_with_equal_dimensions() {
        let cache = Mutex::new(PreparedCache::new(24, 2));
        let first = prepare_with_cache(&cache, input(&[17, 200]));
        let second = prepare_with_cache(&cache, input(&[200, 17]));
        assert_ne!(address(&first), address(&second));
        assert_eq!(first.as_bytes(), [17, 17, 17, 200, 200, 200]);
        assert_eq!(second.as_bytes(), [200, 200, 200, 17, 17, 17]);
    }

    #[test]
    fn least_recently_used_pixels_are_evicted_without_affecting_live_output() {
        let cache = Mutex::new(PreparedCache::new(24, 2));
        let a = input(&[1, 2]);
        let b = input(&[3, 4]);
        let c = input(&[5, 6]);
        let a_pixels = prepare_with_cache(&cache, a.clone());
        let b_pixels = prepare_with_cache(&cache, b.clone());
        let a_hit = prepare_with_cache(&cache, a.clone());
        let _ = prepare_with_cache(&cache, c.clone());
        let mut cache = cache.lock().unwrap();
        assert!(cache.lookup(&a).is_some());
        assert!(cache.lookup(&b).is_none());
        assert!(cache.lookup(&c).is_some());
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.bytes, 12);
        assert_eq!(address(&a_pixels), address(&a_hit));
        assert_eq!(b_pixels.as_bytes(), [3, 3, 3, 4, 4, 4]);
    }

    #[test]
    fn payload_budget_is_enforced_separately_from_entry_budget() {
        let cache = Mutex::new(PreparedCache::new(12, 16));
        let a = input(&[1, 2]);
        let b = input(&[3, 4]);
        let c = input(&[5, 6]);
        let _ = prepare_with_cache(&cache, a.clone());
        let _ = prepare_with_cache(&cache, b.clone());
        let _ = prepare_with_cache(&cache, c.clone());
        let mut cache = cache.lock().unwrap();
        assert_eq!(cache.bytes, 12);
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.lookup(&a).is_none());
        assert!(cache.lookup(&b).is_some());
        assert!(cache.lookup(&c).is_some());
    }

    #[test]
    fn oversized_output_is_returned_without_becoming_resident() {
        let cache = Mutex::new(PreparedCache::new(3, 16));
        let image = input(&[17, 200]);
        let prepared = prepare_with_cache(&cache, image);
        assert_eq!(prepared.as_bytes(), [17, 17, 17, 200, 200, 200]);
        let cache = cache.lock().unwrap();
        assert_eq!(cache.bytes, 0);
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn cache_does_not_keep_grayscale_sources_alive() {
        let cache = Mutex::new(PreparedCache::new(12, 16));
        let source = input(&[17, 200]);
        let weak = Arc::downgrade(&source);
        let pixels = prepare_with_cache(&cache, source);
        assert!(weak.upgrade().is_none());
        let replacement = input(&[3, 4]);
        let _ = prepare_with_cache(&cache, replacement.clone());
        let cache = cache.lock().unwrap();
        assert_eq!(cache.bytes, 6);
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(pixels.as_bytes(), [17, 17, 17, 200, 200, 200]);
    }

    #[test]
    fn making_a_uniquely_owned_source_mutable_cannot_reuse_stale_pixels() {
        let cache = Mutex::new(PreparedCache::new(12, 16));
        let mut source = input(&[17, 200]);
        let old_pixels = prepare_with_cache(&cache, source.clone());
        Arc::make_mut(&mut source).put_pixel(0, 0, image::Luma([33]));
        let new_pixels = prepare_with_cache(&cache, source);
        assert_ne!(address(&old_pixels), address(&new_pixels));
        assert_eq!(new_pixels.as_bytes(), [33, 33, 33, 200, 200, 200]);
        assert_eq!(old_pixels.as_bytes(), [17, 17, 17, 200, 200, 200]);
    }

    #[test]
    fn simultaneous_preparations_publish_one_cached_allocation() {
        let cache = Arc::new(Mutex::new(PreparedCache::new(12, 16)));
        let source = input(&[17, 200]);
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let workers = (0..2)
            .map(|_| {
                let cache = cache.clone();
                let source = source.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    prepare_with_cache(&cache, source)
                })
            })
            .collect::<Vec<_>>();
        barrier.wait();
        let mut prepared = workers.into_iter().map(|worker| worker.join().unwrap());
        let first = prepared.next().unwrap();
        let second = prepared.next().unwrap();
        assert_eq!(address(&first), address(&second));
        assert_eq!(cache.lock().unwrap().bytes, 6);
    }
}
