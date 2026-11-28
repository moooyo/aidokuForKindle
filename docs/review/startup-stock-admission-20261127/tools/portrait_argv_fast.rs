//! Scratch-only candidate: recognize the installed launcher's exact portrait argv.

use super::{Arguments, DeviceProfile};
use clap::ValueEnum;
use std::ffi::OsStr;

fn canonical<T: IntoIterator<Item = S>, S: AsRef<OsStr>>(args: T) -> Option<Arguments> {
    let mut args = args.into_iter();
    if args.next()?.as_ref() != "--kindle" || args.next()?.as_ref() != "--device" {
        return None;
    }
    let profile = args.next()?;
    let device = DeviceProfile::value_variants()
        .iter()
        .copied()
        .find(|profile_id| profile.as_ref() == profile_id.id())?;
    if args.next()?.as_ref() != "--capture-native-portrait" {
        return None;
    }
    let capture_sleep_capability = match args.next() {
        None => false,
        Some(value) if value.as_ref() == "--capture-sleep-capability" && args.next().is_none() => true,
        Some(_) => return None,
    };
    // These are the full parser's defaults for this exact input. Keep the
    // construction exhaustive and compare the entire object with Clap in tests.
    Some(Arguments {
        capture_native_portrait: true,
        capture_sleep_capability,
        authorize_native_portrait_resume: None,
        native_power_state: false,
        native_power_state_timeout_ms: 700,
        startup_serial_preparation: false,
        startup_eager_covers: false,
        print_startup_options: false,
        device,
        kindle: true,
        demo: false,
        offline: false,
        screen: "library".into(),
        landscape: false,
        resume: false,
        data_dir: None,
        capture: None,
        state_output: None,
        performance_trace: None,
        capture_settle_covers: false,
        actions: None,
        exit_after_ms: None,
        import: None,
    })
}

pub(super) fn select<T: IntoIterator<Item = S>, S: AsRef<OsStr>, R>(
    fast: bool,
    argv: impl FnOnce() -> T,
    full: impl FnOnce() -> R,
    accept: impl FnOnce(Arguments) -> R,
) -> (R, &'static str) {
    if fast {
        if let Some(arguments) = canonical(argv()) {
            return (accept(arguments), "argv_fast");
        }
        return (full(), "argv_fallback");
    }
    (full(), "argv_full")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    fn args(profile: &str, capability: bool) -> Vec<OsString> {
        let mut args = vec!["--kindle", "--device", profile, "--capture-native-portrait"];
        if capability {
            args.push("--capture-sleep-capability");
        }
        args.into_iter().map(OsString::from).collect()
    }

    fn full(args: &[OsString]) -> Result<Arguments, clap::Error> {
        Arguments::try_parse_from(std::iter::once(OsStr::new("aidoku")).chain(args.iter().map(OsString::as_os_str)))
    }

    fn same(a: Result<Arguments, clap::Error>, b: Result<Arguments, clap::Error>) {
        match (a, b) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(a), Err(b)) => assert_eq!((a.kind(), a.exit_code(), a.to_string()),
                                          (b.kind(), b.exit_code(), b.to_string())),
            _ => panic!("Candidate changed argument acceptance"),
        }
    }

    #[test]
    fn exact_launcher_shapes_match_every_full_parser_field() {
        for profile in DeviceProfile::value_variants() {
            for capability in [false, true] {
                let words = args(profile.id(), capability);
                let (candidate, route) = select(true, || &words, || panic!("Canonical argv fell back"), Ok);
                assert_eq!(route, "argv_fast");
                same(candidate, full(&words));
            }
        }
    }

    #[test]
    fn both_arms_use_the_existing_parser_for_every_noncanonical_form() {
        let original = args("scribe", true);
        let shapes: &[&[&str]] = &[
            &[], &["--kindle"], &["--capture-native-portrait"], &["--capture-sleep-capability"],
            &["--kindle", "--device", "pw6"], &["--kindle", "--native-power-state"],
            &["--kindle", "--device", "scribe", "--authorize-native-portrait-resume", "1"],
            &["--kindle", "--device=scribe", "--capture-native-portrait"],
            &["--kindle", "--capture-native-portrait", "--device", "scribe"],
            &["--kindle", "--capture-native-portrait"], &["--help"], &["--version"],
            &["--print-startup-options"],
        ];
        let mut cases: Vec<Vec<OsString>> = shapes.iter().map(|shape| shape.iter().map(OsString::from).collect()).collect();
        for i in 0..original.len() {
            let mut changed = original.clone();
            changed.remove(i);
            if i != original.len() - 1 { cases.push(changed); }
            for replacement in [OsString::from("--"), OsString::from(""), OsString::from_vec(vec![0xff])] {
                let mut changed = original.clone();
                changed[i] = replacement;
                cases.push(changed);
            }
        }
        for alias in ["paperwhite6", "scribe1", "scribe2022", "scribe2024", "scribe2025", "Scribe", "other"] {
            cases.push(args(alias, true));
        }
        for tail in ["--kindle", "--capture-native-portrait", "--capture-sleep-capability", "--unknown", "--help",
                     "--version", "--demo", "--performance-trace=/tmp/unused", "--print-startup-options",
                     "--offline", "--native-power-state", "--authorize-native-portrait-resume=2"] {
            let mut changed = original.clone();
            changed.push(tail.into());
            cases.push(changed);
        }
        for words in cases {
            assert!(canonical(&words).is_none(), "{words:?}");
            for enabled in [false, true] {
                let (actual, route) = select(enabled, || &words, || full(&words), Ok);
                assert_eq!(route, if enabled { "argv_fallback" } else { "argv_full" });
                same(actual, full(&words));
            }
        }
    }

    #[test]
    fn disabled_arm_does_not_read_candidate_argv() {
        let words = args("pw6", true);
        let (parsed, route) = select(
            false,
            || -> Vec<OsString> { panic!("B parser ran in A") },
            || full(&words).unwrap(),
            std::convert::identity,
        );
        assert_eq!(route, "argv_full");
        assert_eq!(parsed.device, DeviceProfile::Pw6);
    }
}
