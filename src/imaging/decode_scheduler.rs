//! Delegates to `kindle_imaging::decode_scheduler` in `kindle-dev-kit`,
//! specializing the scoped helpers to `anyhow::Result` for Aidoku callers.

use anyhow::Result;

pub use kindle_imaging::decode_scheduler::{
    DecodeCancellation, DecodeCancelled, DecodePermit, WorkContext, current_work_context,
    try_spare_decode_permit,
};

pub fn is_decode_cancelled(error: &anyhow::Error) -> bool {
    error.downcast_ref::<DecodeCancelled>().is_some()
}

pub fn check_decode_cancelled() -> Result<()> {
    kindle_imaging::decode_scheduler::check_decode_cancelled().map_err(Into::into)
}

pub fn with_background_decode<T>(
    cancellation: Option<&DecodeCancellation>,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    kindle_imaging::decode_scheduler::with_background_decode(cancellation, operation)
}

pub(crate) fn with_decode_cancellation<T>(
    cancellation: &DecodeCancellation,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    kindle_imaging::decode_scheduler::with_decode_cancellation(cancellation, operation)
}

pub(crate) fn without_decode_cancellation<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    kindle_imaging::decode_scheduler::without_decode_cancellation(operation)
}

pub(super) fn with_work_context<T>(
    work: WorkContext,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    kindle_imaging::decode_scheduler::with_work_context(work, operation)
}

pub(crate) fn decode_permit() -> Result<DecodePermit<'static>> {
    kindle_imaging::decode_scheduler::decode_permit().map_err(Into::into)
}
