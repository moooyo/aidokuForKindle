//! Native portrait calibration and startup snapshot observation backed by
//! `kindle_hw::supervisor_protocol::SupervisorContext`.

use anyhow::{Context, Result};
use kindle_hw::{
    orientation::{
        NativePortraitCalibration, NativePortraitOrientation as HwPortraitOrientation,
    },
    supervisor_protocol::{
        NativeSnapshotRecord, SnapshotEpdc, SnapshotPortrait, SupervisorContext,
    },
};
use slint_backend_kindle::{
    NativeFramebufferObservation, NativePortraitOrientation, NativePortraitSensorHandle,
    NativePortraitSensorObservation,
};

/// A current holding pose and a separately calibrated physical scanout pose.
pub struct NativePortraitObservation {
    pub automatic: bool,
    /// True only when the current recognized sensor supplied a valid pose.
    pub holding_from_sensor: bool,
    pub holding: NativePortraitOrientation,
    pub scanout: NativePortraitOrientation,
    pub framebuffer: NativeFramebufferObservation,
    /// Validated open descriptor handed to the event loop to avoid a startup close/reopen RCU stall.
    pub sensor: Option<NativePortraitSensorHandle>,
}

#[derive(Clone)]
pub struct NativePresentationContext {
    snapshot: NativeSnapshotRecord,
    baseline_calibration: Option<NativePortraitCalibration>,
}

impl NativePresentationContext {
    /// An unmanaged invocation (`KINDLE_SUP_DIR` unset) returns `Ok(None)`.
    /// A supervised invocation reads `native-snapshot` from the authenticated
    /// `SupervisorContext`.
    pub fn from_environment() -> Result<Option<Self>> {
        let Some(ctx) = SupervisorContext::from_env()
            .context("Open authenticated supervisor context for native presentation")?
        else {
            return Ok(None);
        };
        let Some(snapshot) = ctx
            .read_native_snapshot()
            .context("Read supervisor native-snapshot record")?
        else {
            return Ok(None);
        };
        Ok(Some(Self::from_snapshot(snapshot)))
    }

    pub fn from_snapshot(snapshot: NativeSnapshotRecord) -> Self {
        let baseline_calibration = match snapshot.portrait {
            SnapshotPortrait::Direction(dir) => Some(NativePortraitCalibration {
                baseline_direction: Some(dir),
                baseline_rotation: snapshot.fb_rotate,
            }),
            SnapshotPortrait::Fixed | SnapshotPortrait::Calibrated | SnapshotPortrait::None => None,
        };
        Self {
            snapshot,
            baseline_calibration,
        }
    }

    pub const fn baseline_calibration(&self) -> Option<NativePortraitCalibration> {
        self.baseline_calibration
    }

    pub const fn output_inverted(&self) -> Option<bool> {
        match self.snapshot.epdc {
            SnapshotEpdc::Y8 => Some(false),
            SnapshotEpdc::Y8Inv => Some(true),
            SnapshotEpdc::Framebuffer | SnapshotEpdc::None => None,
        }
    }

    /// Run before the initial native framebuffer or input is acquired.
    pub fn observe_startup(&self) -> Result<NativePortraitObservation> {
        let framebuffer = slint_backend_kindle::probe_native_framebuffer()
            .context("Observe the native framebuffer without acquiring display ownership")?;
        let Some(calibration) = self.baseline_calibration else {
            return Ok(NativePortraitObservation {
                automatic: false,
                holding_from_sensor: false,
                holding: NativePortraitOrientation::Up,
                scanout: NativePortraitOrientation::Up,
                framebuffer,
                sensor: None,
            });
        };
        let scanout_hw = calibration
            .resolve_direction(framebuffer.rotation)
            .context("The native framebuffer changed outside the calibrated portrait transition")?;
        let scanout = to_backend_orientation(scanout_hw);
        let (observation, handle) =
            slint_backend_kindle::observe_native_portrait_sensor_retained()
                .context("Observe the current trusted native portrait sensor")?
                .context("The calibrated portrait sensor is unavailable")?;
        let (holding, holding_from_sensor) =
            resolve_current_holding(scanout, Some(observation))?;
        Ok(NativePortraitObservation {
            automatic: true,
            holding_from_sensor,
            holding,
            scanout,
            framebuffer,
            sensor: Some(handle),
        })
    }
}

fn to_backend_orientation(dir: HwPortraitOrientation) -> NativePortraitOrientation {
    match dir {
        HwPortraitOrientation::Up => NativePortraitOrientation::Up,
        HwPortraitOrientation::Down => NativePortraitOrientation::Down,
    }
}

fn resolve_current_holding(
    scanout: NativePortraitOrientation,
    observation: Option<NativePortraitSensorObservation>,
) -> Result<(NativePortraitOrientation, bool)> {
    let sensor = observation.context("The calibrated portrait sensor is unavailable")?;
    Ok(match sensor.pose {
        Some(pose) => (pose, true),
        None => (scanout, false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn snapshot_calibration_resolves_portrait_half_turns() {
        let snap = NativeSnapshotRecord {
            generation: 1,
            nonce: NONCE.to_owned(),
            epdc: SnapshotEpdc::Y8Inv,
            portrait: SnapshotPortrait::Direction(HwPortraitOrientation::Up),
            fb_rotate: 1,
        };
        let ctx = NativePresentationContext::from_snapshot(snap);
        assert_eq!(ctx.output_inverted(), Some(true));
        let cal = ctx.baseline_calibration().expect("direction calibration");
        assert_eq!(cal.resolve_direction(1), Some(HwPortraitOrientation::Up));
        assert_eq!(cal.resolve_direction(3), Some(HwPortraitOrientation::Down));
        assert_eq!(cal.resolve_direction(0), None);
        assert_eq!(cal.resolve_direction(2), None);
    }

    #[test]
    fn fixed_snapshot_has_no_dynamic_calibration() {
        let snap = NativeSnapshotRecord {
            generation: 1,
            nonce: NONCE.to_owned(),
            epdc: SnapshotEpdc::Y8,
            portrait: SnapshotPortrait::Fixed,
            fb_rotate: 0,
        };
        let ctx = NativePresentationContext::from_snapshot(snap);
        assert_eq!(ctx.output_inverted(), Some(false));
        assert!(ctx.baseline_calibration().is_none());
    }

    #[test]
    fn valid_holding_sample_remains_independent_and_flat_falls_back_to_scanout() {
        assert_eq!(
            resolve_current_holding(
                NativePortraitOrientation::Down,
                Some(NativePortraitSensorObservation { pose: None }),
            )
            .unwrap(),
            (NativePortraitOrientation::Down, false)
        );
        assert_eq!(
            resolve_current_holding(
                NativePortraitOrientation::Up,
                Some(NativePortraitSensorObservation {
                    pose: Some(NativePortraitOrientation::Down),
                }),
            )
            .unwrap(),
            (NativePortraitOrientation::Down, true)
        );
        assert!(resolve_current_holding(NativePortraitOrientation::Up, None).is_err());
    }
}
