//! Scratch-only scheduler snapshots for the thread performing the Library draw.

use std::{
    fs::File,
    io::{ErrorKind, Read},
    time::Instant,
};

pub const BUILD_ID: &str = "aidoku-draw-wait-unprepared";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Counters {
    ready: u64,
    sleep: u64,
    io: u64,
}

fn scheduler_ns(value: &str) -> Option<u64> {
    // Linux 4.9 sched_debug's SPLIT_NS prints milliseconds with six decimals.
    let (whole, fractional) = value.split_once('.')?;
    if whole.is_empty() || fractional.len() != 6
        || !whole.bytes().chain(fractional.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    whole.parse::<u64>().ok()?.checked_mul(1_000_000)?
        .checked_add(fractional.parse().ok()?)
}

fn counters(text: &str) -> Option<Counters> {
    let mut values = [None; 4];
    for (name, value) in text.lines().filter_map(|line| line.split_once(':')) {
        let index = match name.trim() {
            "se.statistics.wait_sum" => 0,
            "se.statistics.sum_sleep_runtime" => 1,
            "se.statistics.iowait_sum" => 2,
            "policy" => 3,
            _ => continue,
        };
        let value = value.trim();
        let number = if index == 3 {
            (value == "0").then_some(0)? // SCHED_NORMAL, the qualified CFS path.
        } else {
            scheduler_ns(value)?
        };
        if values[index].replace(number).is_some() {
            return None;
        }
    }
    let [Some(ready), Some(sleep), Some(io), Some(0)] = values else { return None };
    (io <= sleep).then_some(Counters { ready, sleep, io })
}

fn read_once(file: &mut File, buf: &mut [u8]) -> Option<usize> {
    loop {
        match file.read(buf) {
            Ok(count) => return Some(count),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
}

pub(crate) struct Snapshot {
    started: Instant,
    before_file: File,
    after_file: File,
    before_bytes: [u8; 8192],
    before_len: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct WaitSample {
    pub outer_ns: u64,
    pub ready_ns: u64,
    pub sleep_ns: u64,
    pub io_ns: u64,
}

impl Snapshot {
    fn from_files(mut before_file: File, after_file: File) -> Option<Self> {
        // Lab126 adds scheduler debug rows not present in the upstream dump.
        // Open both descriptors and prepare the buffer before starting the
        // outer timer so open/close, EOF checks and parsing stay outside it.
        let mut before_bytes = [0; 8192];
        let started = Instant::now();
        let before_len = read_once(&mut before_file, &mut before_bytes)?;
        if before_len == 0 || before_len == before_bytes.len() {
            return None;
        }
        Some(Self { started, before_file, after_file, before_bytes, before_len })
    }

    pub(crate) fn read() -> Option<Self> {
        // Self-sampling means the measured thread is running at both boundaries.
        // single_open populates proc_sched_show_task on read(), not on open().
        let before_file = File::open("/proc/thread-self/sched").ok()?;
        let after_file = File::open("/proc/thread-self/sched").ok()?;
        Self::from_files(before_file, after_file)
    }

    pub(crate) fn finish(mut self) -> Option<WaitSample> {
        let mut after_bytes = [0; 8192];
        let mut after_used = 0;
        let mut ended = None;
        loop {
            let count = read_once(&mut self.after_file, after_bytes.get_mut(after_used..)?)?;
            if count == 0 {
                break;
            }
            ended = Some(Instant::now());
            after_used += count;
            if after_used == after_bytes.len() {
                return None;
            }
        }
        let ended = ended?;
        // Confirm the start read reached EOF without adding a syscall inside
        // the start edge; then drop both descriptors and parse both snapshots.
        let mut extra = [0; 1];
        if read_once(&mut self.before_file, &mut extra)? != 0 {
            return None;
        }
        drop(self.before_file);
        drop(self.after_file);
        let start = counters(std::str::from_utf8(&self.before_bytes[..self.before_len]).ok()?.strip_suffix('\n')?)?;
        let end = counters(std::str::from_utf8(&after_bytes[..after_used]).ok()?.strip_suffix('\n')?)?;
        let outer_ns = u64::try_from(ended.checked_duration_since(self.started)?.as_nanos()).ok()?;
        let ready_ns = end.ready.checked_sub(start.ready)?;
        let sleep_ns = end.sleep.checked_sub(start.sleep)?;
        let io_ns = end.io.checked_sub(start.io)?;
        (io_ns <= sleep_ns && ready_ns.checked_add(sleep_ns)? <= outer_ns)
            .then_some(WaitSample { outer_ns, ready_ns, sleep_ns, io_ns })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, thread, time::Duration};

    const EXAMPLE: &str = "aidoku (42, #threads: 5)\nse.statistics.wait_sum : 120.123456\n\
        se.statistics.sum_sleep_runtime : 80.200000\nse.statistics.iowait_sum : 8.000003\npolicy : 0";

    #[test]
    fn milliseconds_are_not_seconds_or_ticks() {
        assert_eq!(counters(EXAMPLE), Some(Counters { ready: 120_123_456, sleep: 80_200_000, io: 8_000_003 }));
    }

    #[test]
    fn refuse_missing_disabled_duplicate_or_wrong_scheduler_fields() {
        for bad in ["policy : 0".into(), EXAMPLE.replace("policy : 0", "policy : 1"),
                    EXAMPLE.replace("wait_sum", "wait_start"), EXAMPLE.replace("80.200000", "1.000000"),
                    format!("{EXAMPLE}\nse.statistics.wait_sum : 120.123456")]
        {
            assert_eq!(counters(&bad), None);
        }
        for value in ["-1.000000", "1.0", "2.00000a", "+2.000000", "18446744074000.000000"] {
            assert_eq!(scheduler_ns(value), None);
        }
    }

    #[test]
    fn snapshot_reads_both_files_and_rejects_unconsumed_start_bytes() {
        let dir = std::env::temp_dir().join(format!("aidoku-draw-wait-probe-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let before_path = dir.join("before");
        let after_path = dir.join("after");
        let after_body = "aidoku (42, #threads: 5)\nse.statistics.wait_sum : 122.123456\n\
            se.statistics.sum_sleep_runtime : 85.200000\nse.statistics.iowait_sum : 11.000003\npolicy : 0\n";
        std::fs::write(&before_path, format!("{EXAMPLE}\n")).unwrap();
        std::fs::write(&after_path, after_body).unwrap();
        let snap = Snapshot::from_files(File::open(&before_path).unwrap(), File::open(&after_path).unwrap()).unwrap();
        thread::sleep(Duration::from_millis(15));
        let sample = snap.finish().unwrap();
        assert!(sample.outer_ns >= 10_000_000);
        assert_eq!((sample.ready_ns, sample.sleep_ns, sample.io_ns), (2_000_000, 5_000_000, 3_000_000));

        // If the start descriptor has unread bytes left, finish() must refuse.
        let snap = Snapshot::from_files(File::open(&before_path).unwrap(), File::open(&after_path).unwrap()).unwrap();
        std::fs::OpenOptions::new().append(true).open(&before_path).unwrap().write_all(b"x").unwrap();
        assert!(snap.finish().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
