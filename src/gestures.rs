//! Pointer pagination observed before forwarding input to Slint.
//!
//! Ordinary taps and stationary holds pass through unchanged. Once a drag is
//! recognized, the caller sends `WindowEvent::PointerExited` to cancel the child
//! control's press and hold, then suppresses raw events while `consume` is true.
//! A valid horizontal swipe changes the page only on release. This keeps the
//! contents stationary throughout the gesture and avoids intercepting child taps.

pub use kindle_hw::gestures::{
    MAX_SWIPE_DURATION, PaginationDecision, PointerPagination, SWIPE_DISTANCE,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn at(start: Instant, milliseconds: u64) -> Instant {
        start + Duration::from_millis(milliseconds)
    }

    #[test]
    fn normal_child_taps_pass_through() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        assert_eq!(
            gesture.press(140.0, 360.0, start, true),
            PaginationDecision::default()
        );
        assert_eq!(
            gesture.move_to(144.0, 364.0, at(start, 60), true),
            PaginationDecision::default()
        );
        assert_eq!(
            gesture.release(144.0, 364.0, at(start, 100), true),
            PaginationDecision::default()
        );
    }

    #[test]
    fn stationary_long_holds_preserve_child_callbacks() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(140.0, 360.0, start, true);
        assert_eq!(
            gesture.move_to(143.0, 362.0, at(start, 600), true),
            PaginationDecision::default()
        );
        assert_eq!(
            gesture.release(143.0, 362.0, at(start, 1_200), true),
            PaginationDecision::default()
        );
    }

    #[test]
    fn left_swipe_cancels_child_once_and_advances_on_release() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(480.0, 420.0, start, true);
        assert_eq!(
            gesture.move_to(440.0, 420.0, at(start, 100), true),
            PaginationDecision {
                cancel_children: true,
                consume: true,
                turn: None
            }
        );
        assert_eq!(
            gesture.move_to(300.0, 420.0, at(start, 200), true),
            PaginationDecision {
                cancel_children: false,
                consume: true,
                turn: None
            }
        );
        assert_eq!(
            gesture.release(180.0, 420.0, at(start, 300), true),
            PaginationDecision {
                cancel_children: false,
                consume: true,
                turn: Some(1)
            }
        );
    }

    #[test]
    fn right_swipe_goes_to_the_previous_list_page() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(180.0, 420.0, start, true);
        gesture.move_to(300.0, 420.0, at(start, 100), true);
        assert_eq!(
            gesture.release(480.0, 420.0, at(start, 300), true).turn,
            Some(-1)
        );
    }

    #[test]
    fn release_without_a_move_still_cancels_child_before_paging() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(480.0, 420.0, start, true);
        assert_eq!(
            gesture.release(180.0, 420.0, at(start, 300), true),
            PaginationDecision {
                cancel_children: true,
                consume: true,
                turn: Some(1)
            }
        );
    }

    #[test]
    fn returning_to_the_origin_consumes_release_without_paging() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(480.0, 420.0, start, true);
        gesture.move_to(400.0, 420.0, at(start, 100), true);
        assert_eq!(
            gesture.release(480.0, 420.0, at(start, 300), true),
            PaginationDecision {
                cancel_children: false,
                consume: true,
                turn: None
            }
        );
    }

    #[test]
    fn vertical_and_diagonal_drags_do_not_activate_children_or_page() {
        let start = Instant::now();
        for (x, y) in [(240.0, 600.0), (100.0, 560.0)] {
            let mut gesture = PointerPagination::default();
            gesture.press(240.0, 420.0, start, true);
            assert!(gesture.move_to(x, y, at(start, 100), true).cancel_children);
            assert_eq!(
                gesture.release(x, y, at(start, 300), true),
                PaginationDecision {
                    cancel_children: false,
                    consume: true,
                    turn: None
                }
            );
        }
    }

    #[test]
    fn distance_and_time_limits_are_inclusive() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(100.0, 100.0, start, true);
        assert_eq!(
            gesture.release(67.0, 100.0, at(start, 900), true).turn,
            Some(1)
        );
        gesture.press(100.0, 100.0, start, true);
        assert_eq!(
            gesture.release(67.01, 100.0, at(start, 900), true),
            PaginationDecision::default()
        );
        gesture.press(100.0, 100.0, start, true);
        assert_eq!(
            gesture.release(67.0, 100.0, at(start, 901), true),
            PaginationDecision {
                cancel_children: true,
                consume: true,
                turn: None
            }
        );
    }

    #[test]
    fn captured_swipe_expiration_never_becomes_a_child_click() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(480.0, 420.0, start, true);
        gesture.move_to(400.0, 420.0, at(start, 100), true);
        assert_eq!(
            gesture.release(180.0, 420.0, at(start, 901), true),
            PaginationDecision {
                cancel_children: false,
                consume: true,
                turn: None
            }
        );
    }

    #[test]
    fn disabling_pagination_clears_observation() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        assert_eq!(
            gesture.press(480.0, 420.0, start, false),
            PaginationDecision::default()
        );
        assert_eq!(
            gesture.release(180.0, 420.0, at(start, 300), true),
            PaginationDecision::default()
        );
        gesture.press(480.0, 420.0, start, true);
        gesture.move_to(400.0, 420.0, at(start, 100), true);
        assert!(gesture.release(180.0, 420.0, at(start, 300), false).consume);
        assert_eq!(
            gesture.release(180.0, 420.0, at(start, 400), true),
            PaginationDecision::default()
        );
    }

    #[test]
    fn cancellation_and_orphan_events_do_not_page() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(480.0, 420.0, start, true);
        gesture.cancel();
        assert_eq!(
            gesture.move_to(180.0, 420.0, at(start, 100), true),
            PaginationDecision::default()
        );
        assert_eq!(
            gesture.release(180.0, 420.0, at(start, 300), true),
            PaginationDecision::default()
        );
    }

    #[test]
    fn invalid_coordinates_and_clock_order_do_not_page() {
        let start = Instant::now();
        let mut gesture = PointerPagination::default();
        gesture.press(f32::NAN, 420.0, start, true);
        assert_eq!(
            gesture.release(180.0, 420.0, at(start, 100), true),
            PaginationDecision::default()
        );
        gesture.press(480.0, 420.0, at(start, 100), true);
        assert_eq!(gesture.release(180.0, 420.0, start, true).turn, None);
        gesture.press(480.0, 420.0, start, true);
        assert_eq!(
            gesture
                .move_to(f32::INFINITY, 420.0, at(start, 100), true)
                .turn,
            None
        );
    }
}
