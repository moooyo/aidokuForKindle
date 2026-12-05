//! Yield to the renderer before any synchronous sleep checkpoint work,
//! delegating to `kindle-hw::sleep_runtime`.

pub(crate) use kindle_hw::sleep_runtime::{CoverProgress, SleepCoverRuntime};
