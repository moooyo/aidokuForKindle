//! Scratch-only scheduler snapshots for the thread performing the Library draw.

use std::{fs::File, io::Read, time::Instant};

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

pub(crate) struct Snapshot {
    started: Instant,
    ended: Instant,
    values: Counters,
}

#[derive(Clone, Copy, Debug)]
pub struct WaitSample {
    pub outer_ns: u64,
    pub ready_ns: u64,
    pub sleep_ns: u64,
    pub io_ns: u64,
}

impl Snapshot {
    pub(crate) fn read() -> Option<Self> {
        // Self-sampling means the measured thread is running at both boundaries.
        // Only use the curated fields; sched_debug also prints unrelated state.
        let started = Instant::now();
        let mut file = File::open("/proc/thread-self/sched").ok()?;
        // Lab126 adds scheduler debug rows not present in the upstream dump.
        let mut bytes = [0; 8192];
        let mut used = 0;
        loop {
            let count = file.read(bytes.get_mut(used..)?).ok()?;
            if count == 0 { break; }
            used += count;
            if used == bytes.len() { return None; }
        }
        let text = std::str::from_utf8(&bytes[..used]).ok()?;
        let values = counters(text.strip_suffix('\n')?)?;
        Some(Self { started, ended: Instant::now(), values })
    }

    pub(crate) fn finish(self) -> Option<WaitSample> {
        let end = Self::read()?;
        let outer_ns = u64::try_from(end.ended.checked_duration_since(self.started)?.as_nanos()).ok()?;
        let ready_ns = end.values.ready.checked_sub(self.values.ready)?;
        let sleep_ns = end.values.sleep.checked_sub(self.values.sleep)?;
        let io_ns = end.values.io.checked_sub(self.values.io)?;
        (io_ns <= sleep_ns && ready_ns.checked_add(sleep_ns)? <= outer_ns)
            .then_some(WaitSample { outer_ns, ready_ns, sleep_ns, io_ns })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
