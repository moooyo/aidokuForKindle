//! Record cold-boot `mincore(2)` page residency of `/proc/self/exe` right after
//! Library Frame #1 submits so `aidoku-launcher` can issue ascending sequential
//! `pread(2)` bursts on subsequent cold boots under Kindle's 4 KiB readahead.

#[cfg(target_os = "linux")]
mod imp {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        os::unix::fs::OpenOptionsExt,
        path::Path,
    };

    const PAGE_SIZE: usize = 4096;
    const MERGE_GAP_BYTES: usize = 16 * 1024;
    const UPGRADE_MERGE_GAP_BYTES: usize = 0; // avoid double-expanding already-prefetched gaps
    const MAX_COLD_RESIDENT_PAGES: usize = 3072; // 12 MiB; reject warm/post-copy page cache
    const MAX_RECORDED_RANGES: usize = 512;
    const MAX_RECORDED_BYTES: usize = 12 * 1024 * 1024;

    fn resolve_record_plan(flags: u8, recorded_flags: Option<u8>) -> Option<(u8, usize)> {
        let flags = flags & 0b11;
        match recorded_flags.filter(|&v| v <= 3) {
            Some(recorded) => {
                if (flags & !recorded) == 0 {
                    return None;
                }
                Some((recorded | flags, UPGRADE_MERGE_GAP_BYTES))
            }
            None => Some((flags, MERGE_GAP_BYTES)),
        }
    }

    pub(super) fn maybe_record(flags: u8) {
        let Some(out_path) = std::env::var_os("AIDOKU_HOT_PAGES_PATH") else {
            return;
        };
        let Some(stamp) = std::env::var("AIDOKU_HOT_PAGES_STAMP").ok() else {
            return;
        };
        let recorded_flags = std::env::var("AIDOKU_HOT_PAGES_RECORDED_FLAGS")
            .ok()
            .and_then(|v| v.parse::<u8>().ok());
        let Some((effective_flags, merge_gap)) = resolve_record_plan(flags, recorded_flags) else {
            return;
        };
        let _ = record_for_file(
            Path::new("/proc/self/exe"),
            Path::new(&out_path),
            &stamp,
            effective_flags,
            merge_gap,
        );
    }

    pub(super) fn record_for_file(
        exe_path: &Path,
        out_path: &Path,
        stamp: &str,
        flags: u8,
        merge_gap: usize,
    ) -> std::io::Result<bool> {
        if stamp.is_empty()
            || stamp.len() > 160
            || stamp.bytes().any(|b| b <= 0x20 || b >= 0x7f)
        {
            return Ok(false);
        }
        let file = fs::File::open(exe_path)?;
        let len = usize::try_from(file.metadata()?.len()).unwrap_or(0);
        if len < PAGE_SIZE {
            return Ok(false);
        }
        let page_count = len.div_ceil(PAGE_SIZE);
        let resident = sample_mincore(&file, len, page_count)?;
        let total_resident = resident.iter().filter(|&&b| (b & 1) != 0).count();
        if total_resident == 0 || total_resident > MAX_COLD_RESIDENT_PAGES {
            return Ok(false);
        }
        let ranges = merge_resident_ranges(&resident, len, merge_gap);
        if ranges.is_empty() || ranges.len() > MAX_RECORDED_RANGES {
            return Ok(false);
        }
        let total_bytes: usize = ranges.iter().map(|&(_, rlen)| rlen).sum();
        if total_bytes == 0 || total_bytes > MAX_RECORDED_BYTES {
            return Ok(false);
        }

        let mut payload = String::with_capacity(64 + ranges.len() * 20);
        payload.push_str(&format!("v1 {stamp} {len} {}\n", flags & 0b11));
        for (off, rlen) in ranges {
            payload.push_str(&format!("{off:x} {rlen:x}\n"));
        }

        let parent = out_path.parent().unwrap_or_else(|| Path::new("/"));
        let name = out_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("hot-pages.v1");
        let pending = parent.join(format!("{name}.pending.{}", std::process::id()));
        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&pending)?;
        out.write_all(payload.as_bytes())?;
        drop(out);
        if let Err(err) = fs::rename(&pending, out_path) {
            let _ = fs::remove_file(&pending);
            return Err(err);
        }
        Ok(true)
    }

    fn sample_mincore(file: &fs::File, len: usize, page_count: usize) -> std::io::Result<Vec<u8>> {
        use std::os::fd::AsRawFd;
        // SAFETY: mapping a read-only open file descriptor with MAP_SHARED.
        let addr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if addr == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        let mut vec = vec![0u8; page_count];
        // SAFETY: `addr` spans `len` bytes and `vec` has `ceil(len / 4096)` entries.
        let rc = unsafe { libc::mincore(addr, len, vec.as_mut_ptr()) };
        let err = if rc != 0 {
            Some(std::io::Error::last_os_error())
        } else {
            None
        };
        // SAFETY: unmapping the exact address and length returned by mmap above.
        unsafe {
            libc::munmap(addr, len);
        }
        if let Some(err) = err {
            return Err(err);
        }
        Ok(vec)
    }

    pub(super) fn merge_resident_ranges(
        vec: &[u8],
        file_len: usize,
        merge_gap: usize,
    ) -> Vec<(usize, usize)> {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < vec.len() {
            if (vec[i] & 1) == 0 {
                i += 1;
                continue;
            }
            let start = i;
            while i < vec.len() && (vec[i] & 1) != 0 {
                i += 1;
            }
            let off = start * PAGE_SIZE;
            let end = (i * PAGE_SIZE).min(file_len);
            if end <= off {
                continue;
            }
            let len = end - off;
            if let Some(last) = ranges.last_mut()
                && off <= last.0 + last.1 + merge_gap
            {
                let merged_end = (off + len).max(last.0 + last.1);
                last.1 = merged_end - last.0;
            } else {
                ranges.push((off, len));
            }
        }
        ranges
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn merges_nearby_resident_runs_and_clamps_to_file_len() {
            let mut vec = vec![0u8; 40];
            vec[0] = 1;
            vec[1] = 1;
            // Gap of 4 pages (16 KiB) <= 16 KiB -> merged
            vec[6] = 1;
            // Gap of 12 pages (48 KiB) > 16 KiB -> separate range
            vec[19] = 1;
            vec[20] = 1;
            let ranges = merge_resident_ranges(&vec, 20 * 4096 + 123, MERGE_GAP_BYTES);
            assert_eq!(ranges, vec![(0, 7 * 4096), (19 * 4096, 4096 + 123)]);
        }

        #[test]
        fn record_for_file_writes_expected_v1_format() {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("fake-exe");
            let out = dir.path().join("hot-pages.v1");
            fs::write(&exe, vec![0x55u8; 64 * 1024]).unwrap();
            // Touching via read ensures pages are resident (16 pages <= 3072).
            let _ = fs::read(&exe).unwrap();
            let wrote =
                record_for_file(&exe, &out, "65536:123|100:123", 3, MERGE_GAP_BYTES).unwrap();
            assert!(wrote);
            let content = fs::read_to_string(&out).unwrap();
            let mut lines = content.lines();
            assert_eq!(lines.next(), Some("v1 65536:123|100:123 65536 3"));
            assert_eq!(lines.next(), Some("0 10000"));
        }

        #[test]
        fn resolve_record_plan_upgrades_only_when_new_bits_appear() {
            assert_eq!(resolve_record_plan(0, None), Some((0, MERGE_GAP_BYTES)));
            assert_eq!(resolve_record_plan(1, Some(1)), None);
            assert_eq!(resolve_record_plan(0, Some(1)), None);
            assert_eq!(
                resolve_record_plan(2, Some(1)),
                Some((3, UPGRADE_MERGE_GAP_BYTES))
            );
            assert_eq!(
                resolve_record_plan(3, Some(1)),
                Some((3, UPGRADE_MERGE_GAP_BYTES))
            );
            assert_eq!(resolve_record_plan(3, Some(3)), None);
        }
    }
}

pub const FLAG_CONTINUATION: u8 = 1 << 0;
pub const FLAG_CJK: u8 = 1 << 1;

pub fn maybe_record(flags: u8) {
    #[cfg(target_os = "linux")]
    imp::maybe_record(flags);
    #[cfg(not(target_os = "linux"))]
    let _ = flags;
}
