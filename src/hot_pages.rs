//! Record cold-boot `mincore(2)` page residency of `/proc/self/exe` right after
//! Library Frame #1 submits using the shared `kindle-hot-pages` (`KHOT0001`)
//! crate so `aidoku-launcher` can issue ascending sequential `pread(2)` bursts
//! on subsequent cold boots under Kindle's 4 KiB readahead.

#[cfg(target_os = "linux")]
mod imp {
    use std::path::Path;

    use kindle_hot_pages::{RecordConfig, record_current_exe, resolve_record_plan};

    pub(super) fn maybe_record(flags: u8) {
        let Some(out_path) = std::env::var_os("AIDOKU_HOT_PAGES_PATH") else {
            return;
        };
        let config = RecordConfig {
            requested_flags: flags & 0b11,
            ..RecordConfig::default()
        };
        if let Some(recorded_flags) = std::env::var("AIDOKU_HOT_PAGES_RECORDED_FLAGS")
            .ok()
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|&v| v <= 3)
            && resolve_record_plan(Some(recorded_flags), &config).is_none()
        {
            return;
        }
        let _ = record_current_exe(Path::new(&out_path), None, &config);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn resolve_record_plan_upgrades_only_when_new_bits_appear() {
            let plan = |req: u8, rec: Option<u8>| {
                let cfg = RecordConfig {
                    requested_flags: req & 0b11,
                    ..RecordConfig::default()
                };
                resolve_record_plan(rec, &cfg)
            };
            assert_eq!(plan(0, None), Some((0, kindle_hot_pages::DEFAULT_RECORD_MERGE_GAP)));
            assert_eq!(plan(1, Some(1)), None);
            assert_eq!(plan(0, Some(1)), None);
            assert_eq!(plan(2, Some(1)), Some((3, 0)));
            assert_eq!(plan(3, Some(1)), Some((3, 0)));
            assert_eq!(plan(3, Some(3)), None);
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
