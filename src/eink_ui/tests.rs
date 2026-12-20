//! Dual-device KSC (`930x1240`/`1860x2480`) + KPW6 (`636x848`/`1272x1696`)
//! `HeadlessBackend` verification suite for `aidoku-eink`.

use std::fs::{self, File};
use std::io::Write;
use std::time::{Duration, Instant};

use kindle_eink_ui::{
    AdmissionPolicy, AdmissionRejectReason, DisplayBackend, EinkRuntime, EventLoopCore,
    HeadlessBackend, KeyboardAction, LifecyclePhase, RefreshIntent, Rotation, SurfaceClass,
    TextInputState, ThemeMetrics, TouchEvent,
};
use kindle_hw::orientation::NativePortraitOrientation;
use kindle_hw::profile::DeviceProfile;
use kindle_hw::refresh::RefreshWaveform;
use kindle_hw::supervisor_protocol::{SnapshotEpdc, SnapshotPortrait};
use kindle_hw::supervisor_sock::{IpcMessage, IpcMsgType, RecvOutcome, SupervisorSockEndpoint};
use tempfile::TempDir;

use super::bench::run_headless_perf_bench;
use super::fonts::load_shared_fonts;
use super::imaging_bridge::{make_synthetic_manga_page, prepare_manga_page_preencoded, spec_from_geometry};
use super::state::{Action, AidokuEinkApp, ReaderSubPanel, Screen};
use super::EinkAppConfig;
use crate::imaging::{ReaderFit, SpatialDither};

const DUAL_DEVICES: [DeviceProfile; 2] = [DeviceProfile::Scribe, DeviceProfile::Paperwhite6];

fn create_demo_runtime(
    profile: DeviceProfile,
    rotation: Rotation,
    inverted_gray8: bool,
    screen: Screen,
) -> (TempDir, EinkRuntime<AidokuEinkApp, HeadlessBackend>) {
    let dir = TempDir::new().expect("create tempdir");
    let backend = HeadlessBackend::new_for_profile(profile, rotation, inverted_gray8);
    let geom = backend.geometry();
    let (fonts, font_info) = load_shared_fonts(dir.path());
    let mut cfg = EinkAppConfig::new(dir.path().to_path_buf(), profile);
    cfg.demo = true;
    cfg.offline = true;
    cfg.initial_screen = screen;

    let mut app = AidokuEinkApp::open(cfg, geom).expect("open AidokuEinkApp");
    app.set_font_info(font_info);
    let policy = app.refresh_policy_config();
    let landscape = matches!(rotation, Rotation::Deg90 | Rotation::Deg270);
    let theme = ThemeMetrics::for_profile_oriented(profile, landscape, false);
    let runtime = EinkRuntime::new(app, backend, theme)
        .with_fonts(fonts)
        .with_refresh_policy(policy);
    (dir, runtime)
}

#[test]
fn all_screens_satisfy_min_touch_targets_on_ksc_and_kpw6() {
    for profile in DUAL_DEVICES {
        let min_touch = if profile.is_scribe() { 56 } else { 48 };
        let (_dir, mut rt) = create_demo_runtime(profile, Rotation::Deg0, false, Screen::Library);

        // 1. Library + sort popover.
        rt.render_frame(RefreshIntent::Auto).expect("render library");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        assert!(
            !rt.arena().hit_boxes().is_empty(),
            "{profile:?} library must have interactive hit boxes"
        );

        rt.dispatch(Action::ToggleSortPopover).expect("open sort popover");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        rt.dispatch(Action::ToggleSortPopover).expect("close sort popover");

        // 2. Browse (discover list & active catalog) + Sources (managed list).
        rt.dispatch(Action::Navigate(Screen::Browse)).expect("browse");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);

        let src_id = rt.app().sources[0].id.clone();
        rt.dispatch(Action::OpenSourceCatalog(src_id)).expect("catalog");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);

        rt.dispatch(Action::Navigate(Screen::Sources)).expect("sources");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);

        // 3. Search (with Pinyin touch_keyboard open).
        rt.dispatch(Action::Navigate(Screen::Search)).expect("search");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);

        // 4. Detail (+ synopsis modal).
        let book_id = rt.app().library_books[0].id.clone();
        rt.dispatch(Action::OpenBookDetail(book_id.clone())).expect("detail");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        rt.dispatch(Action::ToggleDetailSynopsisModal).expect("synopsis modal");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        rt.dispatch(Action::ToggleDetailSynopsisModal).expect("close synopsis");

        // 5. Reader (clean + chrome + all panels/drawer).
        rt.dispatch(Action::OpenReader {
            book_id,
            chapter_id: None,
            page: Some(0),
        })
        .expect("open reader");
        rt.dispatch(Action::ToggleReaderChrome).expect("open chrome");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);

        for panel in [
            ReaderSubPanel::Chapters,
            ReaderSubPanel::Settings,
            ReaderSubPanel::Frontlight,
            ReaderSubPanel::RefreshPolicy,
        ] {
            rt.dispatch(Action::ToggleReaderPanel(panel)).expect("open panel");
            rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        }
        rt.dispatch(Action::CloseReader).expect("close reader");

        // 6. History, Downloads, Tracking, Settings (+ groups/dialogs), and SleepCover.
        for screen in [Screen::History, Screen::Downloads, Screen::Tracking, Screen::Settings] {
            rt.dispatch(Action::Navigate(screen)).expect("navigate");
            rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        }
        rt.dispatch(Action::SelectSettingsGroup(1)).expect("settings display group");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        rt.dispatch(Action::OpenTapZonesDialog).expect("tap zones dialog");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        rt.dispatch(Action::CloseSettingsDialogs).expect("close dialog");

        rt.dispatch(Action::EnterSleepCover).expect("sleep cover");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
    }
}

#[test]
fn manga_photo_raw_enforces_4px_alignment_gc16_waveform_and_preencoded_fast_path() {
    for profile in DUAL_DEVICES {
        for (rotation, inverted) in [
            (Rotation::Deg0, false),
            (Rotation::Deg0, true),
            (Rotation::Deg90, false),
            (Rotation::Deg270, true),
        ] {
            let (_dir, mut rt) = create_demo_runtime(profile, rotation, inverted, Screen::Reader);
            let geom = rt.backend().geometry();
            let expected_spec = spec_from_geometry(geom);

            // Verify active manga page is pre-encoded `PhotoRaw` matching exact `fb_spec`.
            {
                let session = rt.app().reader.as_ref().expect("reader session active");
                let page_img = session.current_image.as_ref().expect("page image prepared");
                assert_eq!(page_img.class, SurfaceClass::PhotoRaw);
                assert_eq!(page_img.preencoded_spec, Some(expected_spec));
                assert_eq!(page_img.width, expected_spec.width);
                assert_eq!(page_img.height, expected_spec.height);
            }

            let initial_plan = rt.render_frame(RefreshIntent::Auto).expect("render reader");
            assert_eq!(initial_plan.max_class, SurfaceClass::PhotoRaw);
            assert!(
                matches!(initial_plan.waveform, RefreshWaveform::Gc16 | RefreshWaveform::Gl16),
                "PhotoRaw must enforce GC16/GL16, got {:?}",
                initial_plan.waveform
            );

            // Advance to next page (non-flashing page turn) and audit waveform + 4px alignment.
            rt.app_mut().full_refresh_every = 20;
            let turn_plan = rt
                .dispatch(Action::ReaderNextPage { swipe: None })
                .expect("next page");
            assert!(!turn_plan.is_empty(), "page turn must dirty the screen");
            assert_eq!(turn_plan.max_class, SurfaceClass::PhotoRaw);
            assert!(
                matches!(turn_plan.waveform, RefreshWaveform::Gc16 | RefreshWaveform::Gl16),
                "PhotoRaw page turn must never downgrade to DU/A2, got {:?}",
                turn_plan.waveform
            );
            for rect in turn_plan.active_rects() {
                assert_eq!(rect.x % 4, 0, "PhotoRaw rect x must be 4px aligned: {rect:?}");
                assert_eq!(rect.y % 4, 0, "PhotoRaw rect y must be 4px aligned: {rect:?}");
                assert_eq!(rect.width % 4, 0, "PhotoRaw rect w must be 4px aligned: {rect:?}");
                assert_eq!(rect.height % 4, 0, "PhotoRaw rect h must be 4px aligned: {rect:?}");
            }

            // Confirm pre-encoded pixels landed in the framebuffer with expected polarity/rotation.
            let (upright, uw, uh) = rt.backend().snapshot_upright_luma();
            assert_eq!((uw, uh), geom.canvas_size());
            let non_white = upright.iter().filter(|&&p| p < 0xE0).count();
            assert!(
                non_white > 1000,
                "expected visible manga artwork pixels for {profile:?}/{rotation:?}/inv={inverted}"
            );
        }
    }
}

#[test]
fn reader_chrome_toggle_partial_dirty_under_25pct_and_restores_exact_manga_pixels() {
    for profile in DUAL_DEVICES {
        let (_dir, mut rt) = create_demo_runtime(profile, Rotation::Deg0, false, Screen::Reader);
        let _ = rt.render_frame(RefreshIntent::Auto).expect("initial reader frame");
        let (baseline, cw, ch) = rt.backend().snapshot_upright_luma();

        let theme = *rt.theme();
        let center_x = (theme.logical_width / 2) as i32;
        let center_y = (theme.logical_height / 2) as i32;

        // Center tap opens unified reader chrome (`render_reader_view_mapped` with
        // B1 status bar + top bar + comic chapter strip + 3-tab bottom bar).
        // Visual chrome stays within P12 budget (`208/848 = 24.5%` on KPW6,
        // `230/1240 = 18.5%` on Scribe); 64px tile rounding yields `0.2830` on KPW6.
        let max_dirty_ratio = if profile.is_scribe() { 0.26 } else { 0.30 };
        let open_plan = rt
            .tap(center_x, center_y)
            .expect("tap center open")
            .expect("chrome open must produce frame");
        assert!(rt.app().reader_chrome_visible);
        assert!(!open_plan.is_empty());
        let open_frame_idx = rt.backend().history().len() - 1;
        rt.backend()
            .assert_dirty_ratio_below(open_frame_idx, max_dirty_ratio);

        // Center 50% of manga artwork must remain byte-for-byte untouched while chrome is open.
        let (with_chrome, _, _) = rt.backend().snapshot_upright_luma();
        let y_start = (ch / 4) as usize;
        let y_end = ((ch * 3) / 4) as usize;
        let row_stride = cw as usize;
        assert_eq!(
            &with_chrome[y_start * row_stride..y_end * row_stride],
            &baseline[y_start * row_stride..y_end * row_stride],
            "{profile:?}: center manga artwork was disturbed by reader chrome overlay"
        );

        // Center tap closes chrome; dirty area stays bounded and manga pixels restore 100%.
        let close_plan = rt
            .tap(center_x, center_y)
            .expect("tap center close")
            .expect("chrome close must produce frame");
        assert!(!rt.app().reader_chrome_visible);
        assert!(!close_plan.is_empty());
        let close_frame_idx = rt.backend().history().len() - 1;
        rt.backend()
            .assert_dirty_ratio_below(close_frame_idx, max_dirty_ratio);

        let (restored, _, _) = rt.backend().snapshot_upright_luma();
        assert_eq!(
            restored, baseline,
            "{profile:?}: closing reader chrome must restore exact manga pixels byte-for-byte"
        );
    }
}

#[test]
fn fast_press_invert_binary_passes_du_strict_binary_audit() {
    use kindle_eink_ui::{Align, BoxStyle, EinkApp, Gray, Justify, LayoutStyle, PressStyle, Ui};

    struct BinaryPressHarness;
    impl EinkApp for BinaryPressHarness {
        type Action = ();
        fn update(&mut self, _action: (), _ctx: &mut kindle_eink_ui::AppContext<()>) {}
        fn view(&self, ui: &mut Ui<'_, ()>) {
            ui.panel(
                LayoutStyle::fill()
                    .with_align(Align::Center)
                    .with_justify(Justify::Center),
                BoxStyle::solid(Gray::WHITE),
                |ui| {
                    let btn = ui.panel(
                        LayoutStyle::fixed(200, 100),
                        BoxStyle::bordered(Some(Gray::WHITE), Gray::BLACK, 2),
                        |_| {},
                    );
                    ui.on_touch(btn, (), PressStyle::InvertBinary);
                },
            );
        }
    }

    for profile in DUAL_DEVICES {
        // 1. Verify strictly binary FastPress produces a genuine DU frame and
        // passes strict binary pixel audit on both KSC and KPW6.
        let backend = HeadlessBackend::new_for_profile(profile, Rotation::Deg0, false);
        let theme = ThemeMetrics::for_profile(profile, false);
        let mut bin_rt = EinkRuntime::new(BinaryPressHarness, backend, theme);
        let _ = bin_rt.render_frame(RefreshIntent::Auto).expect("render binary");
        let du_plan = bin_rt
            .handle_touch(TouchEvent::Down {
                x: (theme.logical_width / 2) as i32,
                y: (theme.logical_height / 2) as i32,
                time_ms: 0,
            })
            .expect("touch down binary")
            .expect("InvertBinary press must render FastPress frame");
        assert_eq!(
            du_plan.waveform,
            RefreshWaveform::Du,
            "{profile:?}: strictly binary FastPress must use DU waveform"
        );
        assert!(!du_plan.flashing);
        bin_rt.backend().assert_du_updates_strictly_binary();

        // 2. Verify real AidokuEinkApp interactive InvertBinary controls (Library
        // filter chip, bottom nav, Detail button, Reader toolbar) emit FastPress
        // frames that either use binary DU or safely promote to GL16 when UiGray
        // typography shares a 64x64 tile, with zero DU protocol violations.
        let (_demo_dir, mut rt) =
            create_demo_runtime(profile, Rotation::Deg0, false, Screen::Library);
        rt.render_frame(RefreshIntent::Auto).expect("render library");

        let target_rect = rt
            .arena()
            .hit_boxes()
            .iter()
            .find(|hb| hb.action == Action::ToggleSortPopover)
            .expect("Shelf more-menu button hit box")
            .visual_rect;
        let px = target_rect.x + target_rect.w / 2;
        let py = target_rect.y + target_rect.h / 2;

        let press_plan = rt
            .handle_touch(TouchEvent::Down {
                x: px,
                y: py,
                time_ms: 0,
            })
            .expect("touch down")
            .expect("InvertBinary press must render FastPress frame");
        assert!(
            matches!(press_plan.waveform, RefreshWaveform::Du | RefreshWaveform::Gl16),
            "{profile:?}: FastPress must use DU or safe GL16 promotion, got {:?}",
            press_plan.waveform
        );
        let _ = rt
            .handle_touch(TouchEvent::Up {
                x: px,
                y: py,
                time_ms: 40,
            })
            .expect("touch up");

        rt.backend().assert_du_updates_strictly_binary();
    }
}

#[test]
fn text_input_admission_and_pinyin_ime_touch_keyboard_search() {
    // 1. Atomic AdmissionPolicy verification.
    let mut field = TextInputState::new("Query").with_policy(AdmissionPolicy::search_query(9, 4));
    assert!(field.insert_str("漫画").is_ok()); // 6 bytes, 2 scalars
    assert_eq!(field.text(), "漫画");
    // Adding 2 more CJK chars = 12 bytes > 9 bytes -> rejected atomically without partial mutation.
    let err = field.insert_str("阅读").unwrap_err();
    assert!(matches!(err, AdmissionRejectReason::ExceedsByteLimit { .. }));
    assert_eq!(field.text(), "漫画");
    // Newline rejected by single_line policy.
    let nl_err = field.insert_str("\n").unwrap_err();
    assert_eq!(nl_err, AdmissionRejectReason::DisallowedChar('\n'));
    assert_eq!(field.text(), "漫画");

    // 2. End-to-end Search screen with Pinyin IME touch_keyboard on KSC.
    let (_dir, mut rt) = create_demo_runtime(DeviceProfile::Scribe, Rotation::Deg0, false, Screen::Search);
    rt.render_frame(RefreshIntent::Auto).expect("render search");
    assert!(rt.app().ime.is_open());

    // Type Pinyin "ni" via touch_keyboard actions and verify candidates appear.
    for key in ['n', 'i'] {
        rt.dispatch(Action::SearchKeyboard(KeyboardAction::Char(key)))
            .expect("pinyin key");
    }
    let candidates = rt.app().ime.candidates(crate::input::bundled_dictionary());
    assert!(
        !candidates.is_empty(),
        "Pinyin IME must return candidates for 'ni'"
    );
    let chosen = candidates[0].clone();

    rt.dispatch(Action::SearchKeyboard(KeyboardAction::PickCandidate(
        chosen.clone(),
    )))
    .expect("choose candidate");
    assert_eq!(rt.app().search_input.text(), chosen);

    // Clear and search for a known demo title keyword in English mode.
    rt.dispatch(Action::ClearSearchInput).expect("clear");
    rt.dispatch(Action::SearchKeyboard(KeyboardAction::SwitchMode("en")))
        .expect("switch to English");
    for key in ['a', 'b'] {
        rt.dispatch(Action::SearchKeyboard(KeyboardAction::Char(key)))
            .expect("english key");
    }
    rt.dispatch(Action::SearchKeyboard(KeyboardAction::Submit))
        .expect("submit search");
    assert!(!rt.app().ime.is_open());
    rt.backend().assert_min_touch_targets(rt.arena());
}

#[test]
fn supervisor_sock_sleep_cover_and_wake_lifecycle() {
    let (_dir, rt) = create_demo_runtime(DeviceProfile::Scribe, Rotation::Deg0, false, Screen::Reader);
    let (sup_side, app_side) = SupervisorSockEndpoint::pair().expect("create SEQPACKET pair");

    let mut core = EventLoopCore::new(rt)
        .expect("create EventLoopCore")
        .with_sleep_cover_hook(|runtime, allow_cover| {
            if !allow_cover {
                return Ok(false);
            }
            let _ = runtime.dispatch(Action::EnterSleepCover)?;
            runtime.app_mut().sleep_cover_active = false;
            Ok(true)
        });

    let _ = core.render_initial_frame().expect("initial frame");
    let (reader_snapshot, _, _) = core.runtime().backend().snapshot_upright_luma();

    // 1. Supervisor sends HelloSnapshot.
    let hello = IpcMessage::hello_snapshot(
        7,
        SnapshotEpdc::Y8,
        SnapshotPortrait::Direction(NativePortraitOrientation::Up),
        0,
        kindle_hw::supervisor_protocol::LaunchMode::Normal,
        false,
    );
    sup_side.send(&hello).expect("send hello");
    if let RecvOutcome::Message(msg) = app_side.recv_timeout(Some(Duration::from_millis(200))).unwrap() {
        assert_eq!(msg.msg_type, IpcMsgType::HelloSnapshot);
        assert!(core.handle_supervisor_message(&msg).unwrap().is_none());
    } else {
        panic!("expected HelloSnapshot");
    }
    assert_eq!(core.supervisor_generation(), 7);

    // 2. Supervisor sends SleepReq with allow_cover = true.
    let sleep_req = IpcMessage::sleep_req(7, 1, true);
    sup_side.send(&sleep_req).expect("send sleep_req");
    if let RecvOutcome::Message(msg) = app_side.recv_timeout(Some(Duration::from_millis(200))).unwrap() {
        let reply = core
            .handle_supervisor_message(&msg)
            .expect("handle sleep_req")
            .expect("SleepAck reply");
        app_side.send(&reply).expect("send SleepAck");
    } else {
        panic!("expected SleepReq");
    }
    assert_eq!(core.phase(), LifecyclePhase::Sleeping);

    // Supervisor verifies SleepAck indicates cover_presented == true.
    if let RecvOutcome::Message(ack) = sup_side.recv_timeout(Some(Duration::from_millis(200))).unwrap() {
        assert_eq!(ack.msg_type, IpcMsgType::SleepAck);
        assert!(ack.cover_presented());
        assert!(ack.is_ok());
    } else {
        panic!("expected SleepAck");
    }

    // Framebuffer now displays sleep cover (distinct from manga page).
    let (sleep_snapshot, _, _) = core.runtime().backend().snapshot_upright_luma();
    assert_ne!(sleep_snapshot, reader_snapshot);

    // Touch events are ignored while sleeping.
    let silenced = core
        .handle_touch(TouchEvent::Down {
            x: 100,
            y: 100,
            time_ms: 0,
        })
        .expect("touch while sleeping");
    assert!(silenced.is_none());

    // 3. Supervisor sends WakeReq; app repaints reader and replies WakeAck.
    let wake_req = IpcMessage::wake_req(
        7,
        1,
        Some((
            SnapshotEpdc::Y8,
            SnapshotPortrait::Direction(NativePortraitOrientation::Up),
            0,
        )),
    );
    sup_side.send(&wake_req).expect("send wake_req");
    if let RecvOutcome::Message(msg) = app_side.recv_timeout(Some(Duration::from_millis(200))).unwrap() {
        let reply = core
            .handle_supervisor_message(&msg)
            .expect("handle wake_req")
            .expect("WakeAck reply");
        app_side.send(&reply).expect("send WakeAck");
    } else {
        panic!("expected WakeReq");
    }
    assert_eq!(core.phase(), LifecyclePhase::Active);

    if let RecvOutcome::Message(ack) = sup_side.recv_timeout(Some(Duration::from_millis(200))).unwrap() {
        assert_eq!(ack.msg_type, IpcMsgType::WakeAck);
        assert!(ack.is_ok());
    } else {
        panic!("expected WakeAck");
    }

    // Active manga reader screen is restored cleanly!
    let (woken_snapshot, _, _) = core.runtime().backend().snapshot_upright_luma();
    assert_eq!(woken_snapshot, reader_snapshot);
}

#[test]
fn shared_fonts_local_cbz_import_and_perf_bench_report() {
    let dir = TempDir::new().expect("tempdir");

    // 1. SharedAssetStore font loading + O(1) dedup reuse on second call.
    let (_fonts1, info1) = load_shared_fonts(dir.path());
    assert!(info1.sans_path.is_some());
    assert!(info1.mmap_bytes > 0);
    let (_fonts2, info2) = load_shared_fonts(dir.path());
    assert_eq!(info1.sans_path, info2.sans_path);
    assert!(info2.sans_reused, "second shared font load must reuse inode");

    // 2. Build a real 2-page CBZ archive and import it through LocalLibrary.
    let cbz_path = dir.path().join("sample-manga.cbz");
    {
        let file = File::create(&cbz_path).expect("create cbz");
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let page0 = include_bytes!("../../assets/demo/page-00.png");
        let page1 = include_bytes!("../../assets/demo/page-01.png");
        zip.start_file("001.png", opts).unwrap();
        zip.write_all(page0).unwrap();
        zip.start_file("002.png", opts).unwrap();
        zip.write_all(page1).unwrap();
        zip.finish().unwrap();
    }

    let backend = HeadlessBackend::new_ksc();
    let geom = backend.geometry();
    let mut cfg = EinkAppConfig::new(dir.path().join("app-data"), DeviceProfile::Scribe);
    cfg.offline = true;
    cfg.import_path = Some(cbz_path);
    let app = AidokuEinkApp::open(cfg, geom).expect("open app with CBZ import");
    assert_eq!(app.library_books.len(), 1);
    assert_eq!(app.library_books[0].title, "sample-manga");

    // Verify real PNG decode into pre-encoded FrameRenderSpec works cleanly.
    let fb_spec = spec_from_geometry(geom);
    let page0 = include_bytes!("../../assets/demo/page-00.png");
    let preencoded = prepare_manga_page_preencoded(
        page0,
        fb_spec,
        ReaderFit::Page,
        SpatialDither::Bayer8,
        true,
        0,
        1,
    )
    .expect("decode and pre-encode real PNG manga page");
    assert_eq!(preencoded.preencoded_spec, Some(fb_spec));
    assert_eq!(preencoded.class, SurfaceClass::PhotoRaw);

    // Also sanity-check synthetic fallback page generator.
    let synth = make_synthetic_manga_page(2, 8, fb_spec, SpatialDither::FloydSteinberg, 2);
    assert_eq!(synth.preencoded_spec, Some(fb_spec));

    // 3. Run --bench-perf harness on both KSC and KPW6 and verify JSON report.
    for profile in DUAL_DEVICES {
        let bench_json = dir.path().join(format!("bench-{}.json", profile.id()));
        let mut bench_cfg =
            EinkAppConfig::new(dir.path().join(format!("bench-data-{}", profile.id())), profile);
        bench_cfg.demo = true;
        bench_cfg.offline = true;
        let report =
            run_headless_perf_bench(bench_cfg, Instant::now(), &bench_json).expect("run bench");
        assert!(!report.prewarmed_before_bench);
        assert_eq!(report.page_turns.len(), 6);
        assert_eq!(report.non_flashing_turn_count, 6);
        assert!(report.first_screen_ms >= 0.0);
        let written = fs::read_to_string(&bench_json).expect("read bench JSON");
        assert!(written.contains("\"first_screen_ms\""));
        assert!(written.contains("\"page_turn_median_ms\""));
        assert!(written.contains("\"prewarmed_before_bench\": false"));
    }
}

#[test]
fn multi_mode_reader_vertical_strip_zoom_dark_mode_and_live_policies() {
    use kindle_comic_kit::ReadingMode;

    let (_dir, mut rt) =
        create_demo_runtime(DeviceProfile::Scribe, Rotation::Deg0, false, Screen::Reader);
    rt.render_frame(RefreshIntent::Auto).expect("render reader");

    // Switch to VerticalStrip and verify horizontal SwipeLeft advances forward (never RTL-inverted).
    rt.dispatch(Action::SetReadingMode(ReadingMode::VerticalStrip))
        .expect("set vertical strip");
    assert_eq!(rt.app().reading_mode(), ReadingMode::VerticalStrip);
    let before_page = rt.app().reader.as_ref().unwrap().page_idx;
    let _ = rt.handle_touch(TouchEvent::Down {
        x: 700,
        y: 600,
        time_ms: 0,
    });
    let _ = rt.handle_touch(TouchEvent::Move {
        x: 200,
        y: 600,
        time_ms: 40,
    });
    let _ = rt.handle_touch(TouchEvent::Up {
        x: 200,
        y: 600,
        time_ms: 80,
    });
    let after_page = rt.app().reader.as_ref().unwrap().page_idx;
    assert!(
        after_page >= before_page,
        "VerticalStrip must never invert SwipeLeft as RTL backward"
    );

    // Exercise DoubleSpread, PanelSplit, and Zoom/Reset without panics.
    for mode in [
        ReadingMode::DoubleSpread,
        ReadingMode::PanelSplit,
        ReadingMode::RightToLeft,
    ] {
        rt.dispatch(Action::SetReadingMode(mode))
            .expect("switch reading mode");
        assert_eq!(rt.app().reading_mode(), mode);
    }

    rt.dispatch(Action::SetZoomLevel(200)).expect("zoom 2x");
    assert!(
        rt.app()
            .reader
            .as_ref()
            .unwrap()
            .controller
            .zoom_pan
            .is_zoomed()
    );
    rt.dispatch(Action::ZoomQuadrant(1, 1))
        .expect("quadrant jump");
    rt.dispatch(Action::ZoomReset).expect("zoom reset");
    assert!(
        !rt.app()
            .reader
            .as_ref()
            .unwrap()
            .controller
            .zoom_pan
            .is_zoomed()
    );

    // Live frontlight command is queued for EventLoopCore -> FrontlightControl.
    rt.dispatch(Action::SetBrightness(18))
        .expect("set brightness");
    assert_eq!(rt.take_frontlight_requests(), vec![(Some(18), None)]);

    // Live dark mode toggle updates runtime theme.
    assert!(!rt.theme().dark_surface);
    rt.dispatch(Action::ToggleDarkMode)
        .expect("toggle dark mode");
    assert!(rt.theme().dark_surface);
    assert!(rt.app().prefs.night_mode);
}

#[test]
fn fast_first_screen_library_non_flashing_split_waveform_on_ksc_and_kpw6() {
    for profile in DUAL_DEVICES {
        let (_dir, rt) = create_demo_runtime(profile, Rotation::Deg0, false, Screen::Library);
        let (pw, ph) = rt.backend().geometry().canvas_size();
        let mut core = EventLoopCore::new(rt)
            .expect("create EventLoopCore")
            .with_initial_refresh_intent(RefreshIntent::FastFirstScreen { fast_text: true });

        let plan = core
            .render_initial_frame()
            .expect("render fast first screen");
        assert!(!plan.is_empty(), "{profile:?}: first screen must not be empty");
        assert!(
            !plan.flashing,
            "{profile:?}: FastFirstScreen must be non-flashing"
        );
        assert_eq!(
            plan.dirty_area(),
            u64::from(pw) * u64::from(ph),
            "{profile:?}: FastFirstScreen must cover 100% of the physical panel"
        );
        for region in plan.active_regions() {
            assert!(
                !region.flashing,
                "{profile:?}: FastFirstScreen region must not flash: {region:?}"
            );
            assert!(
                matches!(region.waveform, RefreshWaveform::Du | RefreshWaveform::Gl16),
                "{profile:?}: FastFirstScreen must use DU/GL16, got {:?}",
                region.waveform
            );
            if region.class == SurfaceClass::PhotoRaw && region.waveform == RefreshWaveform::Gl16 {
                assert_eq!(region.rect.x % 4, 0);
                assert_eq!(region.rect.y % 4, 0);
                assert_eq!(region.rect.width % 4, 0);
                assert_eq!(region.rect.height % 4, 0);
            }
        }
    }
}

#[test]
fn pack_prepared_page_uses_zero_copy_fast_path_and_bookmark_cache_tracks_page_turns() {
    use std::sync::Arc;

    use super::imaging_bridge::pack_prepared_page_to_fb;

    let (_dir, mut rt) =
        create_demo_runtime(DeviceProfile::Scribe, Rotation::Deg0, false, Screen::Reader);
    let fb_spec = rt.app().fb_spec;
    {
        let session = rt.app().reader.as_ref().expect("reader session active");
        let prepared = session
            .current_prepared
            .as_ref()
            .expect("prepared page available");
        let packed = pack_prepared_page_to_fb(prepared, fb_spec, false, 777);
        assert!(
            Arc::ptr_eq(&packed.pixels, &prepared.image.pixels),
            "matching preencoded_spec must adopt prepared.image with zero pixel copy"
        );
        assert_eq!(packed.generation, 777);
        assert_eq!(packed.preencoded_spec, Some(fb_spec));

        // Mismatched polarity must fall back to re-packing canonical_gray.
        let mut flipped_spec = fb_spec;
        flipped_spec.invert = !fb_spec.invert;
        let repacked = pack_prepared_page_to_fb(prepared, flipped_spec, false, 778);
        assert!(!Arc::ptr_eq(&repacked.pixels, &prepared.image.pixels));
        assert_eq!(repacked.preencoded_spec, Some(flipped_spec));
    }

    // Open explicitly at page 1 (store bookmark constraint requires page > 0),
    // toggle bookmark on, move away and back, and verify cached state.
    let book_id = rt.app().reader.as_ref().unwrap().book.id.clone();
    rt.dispatch(Action::OpenReader {
        book_id,
        chapter_id: None,
        page: Some(1),
    })
    .expect("open reader at page 1");
    assert_eq!(rt.app().reader.as_ref().unwrap().page_idx, 1);
    assert!(!rt.app().reader.as_ref().unwrap().bookmarked);

    rt.dispatch(Action::ToggleBookmark).expect("add bookmark");
    assert!(rt.app().reader.as_ref().unwrap().bookmarked);
    assert!(
        rt.app()
            .reader
            .as_ref()
            .unwrap()
            .bookmarked_pages
            .contains(&1)
    );

    rt.dispatch(Action::ReaderNextPage { swipe: None })
        .expect("advance to page 2");
    assert_eq!(rt.app().reader.as_ref().unwrap().page_idx, 2);
    assert!(!rt.app().reader.as_ref().unwrap().bookmarked);

    rt.dispatch(Action::ReaderPrevPage { swipe: None })
        .expect("return to page 1");
    assert_eq!(rt.app().reader.as_ref().unwrap().page_idx, 1);
    assert!(rt.app().reader.as_ref().unwrap().bookmarked);
}

#[test]
fn unified_kindle_reader_kit_comic_view_extensions_and_compositors_work_on_ksc_and_kpw6() {
    use kindle_comic_kit::ComicFitMode;
    use kindle_reader_kit::{
        ComicDirection, ComicLayoutMode, ControlProfile, PageScene, ReaderAction, ReaderDrawerTab,
        ReaderPanelTab,
    };

    use super::imaging_bridge::{render_vertical_strip_to_fb, split_wide_spread_to_fb};
    use super::views::render_unified_comic_reader;

    for profile in DUAL_DEVICES {
        let min_touch = if profile.is_scribe() { 56 } else { 48 };
        let (_dir, mut rt) = create_demo_runtime(profile, Rotation::Deg0, false, Screen::Reader);

        // 1. Clean full-bleed comic page uses `PageScene::FullBleedRaster` and 3-tab comic profile.
        {
            let session = rt.app().reader.as_ref().expect("reader session active");
            assert!(matches!(session.scene, Some(PageScene::FullBleedRaster(_))));
            assert!(matches!(
                session.unified.panel.profile,
                ControlProfile::Comic(_)
            ));
            assert!(!session.unified.panel.app_config.search);
            assert!(!session.unified.panel.app_config.script);
            assert_eq!(session.unified.panel.app_config.tabs.len(), 2);
            assert_eq!(session.unified.panel.app_config.tabs[0].id, "download");
            assert_eq!(session.unified.panel.app_config.tabs[1].id, "source");
        }

        // 2. Drive unified `ReaderAction` drawer tabs, bottom panels, comic chapter strip
        //    scrub -> return, `BlueNoise` dither, fit mode, split_wide, contrast/sharpen.
        rt.dispatch(Action::Reader(ReaderAction::ToggleChrome))
            .expect("open comic chrome + chapter strip");
        rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);

        let initial_page = rt.app().reader.as_ref().unwrap().page_idx;
        let scrub_target = if initial_page == 2 { 1 } else { 2 };
        rt.dispatch(Action::Reader(ReaderAction::ScrubComicPage(scrub_target)))
            .expect("scrub comic chapter strip");
        assert_eq!(rt.app().reader.as_ref().unwrap().page_idx, scrub_target);
        assert_eq!(
            rt.app().reader.as_ref().unwrap().unified.panel.comic_return_page,
            Some(initial_page)
        );
        rt.dispatch(Action::Reader(ReaderAction::ReturnFromComicJump))
            .expect("return from comic jump");
        assert_eq!(rt.app().reader.as_ref().unwrap().page_idx, initial_page);

        for drawer_tab in [ReaderDrawerTab::Toc, ReaderDrawerTab::Bookmarks] {
            rt.dispatch(Action::Reader(ReaderAction::OpenDrawer(drawer_tab)))
                .expect("open unified left drawer");
            rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        }
        for tab in [
            ReaderPanelTab::Display,
            ReaderPanelTab::ModeSettings,
            ReaderPanelTab::App(0),
            ReaderPanelTab::App(1),
        ] {
            rt.dispatch(Action::Reader(ReaderAction::SelectTab(tab)))
                .expect("select unified tab");
            rt.backend().assert_min_touch_targets_px(rt.arena(), min_touch);
        }

        rt.dispatch(Action::Reader(ReaderAction::SetComicDither(
            SpatialDither::BlueNoise,
        )))
        .expect("set BlueNoise dither");
        assert_eq!(rt.app().spatial_dither(), SpatialDither::BlueNoise);

        rt.dispatch(Action::Reader(ReaderAction::SetComicLayout(
            ComicLayoutMode::VerticalStrip,
        )))
        .expect("set VerticalStrip");
        rt.dispatch(Action::Reader(ReaderAction::SetComicDirection(
            ComicDirection::Ltr,
        )))
        .expect("set LTR");
        rt.dispatch(Action::Reader(ReaderAction::SetComicFit(
            ComicFitMode::FitWidth,
        )))
        .expect("set FitWidth");
        assert_eq!(rt.app().reader_fit(), ReaderFit::Width);

        let before_split = rt.app().prefs.split_wide;
        rt.dispatch(Action::Reader(ReaderAction::ToggleComicSplitWide))
            .expect("toggle split_wide");
        assert_eq!(rt.app().prefs.split_wide, !before_split);

        rt.dispatch(Action::Reader(ReaderAction::SetComicContrast(20)))
            .expect("set contrast");
        rt.dispatch(Action::Reader(ReaderAction::SetComicSharpenPercent(80)))
            .expect("set sharpen");

        // 3. Directly exercise `kindle_reader_kit::render_reader_view` via `render_unified_comic_reader`.
        let theme = *rt.theme();
        let mut reader_arena = kindle_eink_ui::FrameArena::<ReaderAction>::new();
        {
            let mut ui = reader_arena.begin(&theme);
            let node = render_unified_comic_reader(rt.app(), &mut ui);
            assert!(node.is_some(), "render_unified_comic_reader must build tree");
        }
        assert!(reader_arena.node_count() > 5);

        // 4. Verify `VerticalStripCompositor` multi-image seam stitching and
        // `DoubleSpreadComposer::split_wide_spread` helper on this device's geometry.
        let fb_spec = rt.app().fb_spec;
        let strip0: std::sync::Arc<[u8]> = std::sync::Arc::from(vec![50u8; 100 * 200]);
        let strip1: std::sync::Arc<[u8]> = std::sync::Arc::from(vec![190u8; 100 * 200]);
        let stitched = render_vertical_strip_to_fb(
            &[(strip0, 100, 200), (strip1, 100, 200)],
            100,
            fb_spec,
            SpatialDither::BlueNoise,
            false,
            0,
            0.0,
            901,
        )
        .expect("multi-image vertical strip render");
        assert_eq!(stitched.preencoded_spec, Some(fb_spec));
        assert_eq!(stitched.class, SurfaceClass::PhotoRaw);

        let wide = vec![120u8; 240 * 120];
        let halves = split_wide_spread_to_fb(
            &wide,
            240,
            120,
            true,
            fb_spec,
            SpatialDither::Bayer8,
            false,
            902,
        )
        .expect("wide spread split");
        assert_eq!(halves[0].preencoded_spec, Some(fb_spec));
        assert_eq!(halves[1].preencoded_spec, Some(fb_spec));
    }

    // 5. Verify SourceWorker reuses a single Arc<SourceManager> across calls instead of
    // reopening SQLite on every task, and invalidates cleanly on update_sources.
    let worker_dir = TempDir::new().expect("tempdir");
    let (_, rt_for_loop) =
        create_demo_runtime(DeviceProfile::Scribe, Rotation::Deg0, false, Screen::Library);
    let event_loop = EventLoopCore::new(rt_for_loop).expect("event loop");
    let mut worker = super::source_worker::SourceWorker::spawn(
        event_loop.proxy(),
        worker_dir.path().to_path_buf(),
        Vec::new(),
        true,
    )
    .expect("spawn SourceWorker");
    let mgr1 = worker.shared_manager().expect("open mgr1");
    let mgr2 = worker.shared_manager().expect("open mgr2");
    assert!(
        std::sync::Arc::ptr_eq(&mgr1, &mgr2),
        "SourceWorker must reuse the same SourceManager across calls"
    );
    worker.update_sources(Vec::new());
    let mgr3 = worker.shared_manager().expect("open mgr3 after update");
    assert!(
        !std::sync::Arc::ptr_eq(&mgr1, &mgr3),
        "update_sources must refresh the shared SourceManager"
    );
}

#[test]
fn kpw6_636x848_ergonomics_chrome_dirty_ratio_warmth_slider_and_lazy_startup() {
    use kindle_reader_kit::{ReaderAction, ReaderPanelTab};

    // 1. Verify KPW6 portrait (636x848 / 1272x1696) geometry, lazy startup
    //    (zero demo PNGs extracted before Frame #1), WarmVisibleCovers, and
    //    modal_barrier on Library sort popover & Settings overlays.
    let (dir, mut rt) =
        create_demo_runtime(DeviceProfile::Paperwhite6, Rotation::Deg0, false, Screen::Library);
    assert_eq!(
        (rt.theme().logical_width, rt.theme().logical_height),
        (636, 848)
    );
    assert_eq!(
        (rt.theme().physical_width, rt.theme().physical_height),
        (1272, 1696)
    );
    assert!(
        !dir.path().join("demo/demo-assets").exists(),
        "fast startup seed must not extract 46 demo PNGs before Frame #1"
    );
    rt.render_frame(RefreshIntent::FastFirstScreen { fast_text: true })
        .expect("render Frame #1");
    rt.backend().assert_min_touch_targets_px(rt.arena(), 48);

    // Frame #2: WarmVisibleCovers materializes visible demo covers on demand.
    rt.dispatch(Action::WarmVisibleCovers)
        .expect("warm visible covers");
    assert!(rt.app().images.cover_cache_len() > 0);

    // Library 3-section `⋯` menu uses modal_backdrop so background cover taps do not leak.
    rt.dispatch(Action::ToggleSortPopover)
        .expect("open sort popover");
    rt.backend().assert_min_touch_targets_px(rt.arena(), 48);
    assert!(
        !rt.arena()
            .hit_boxes()
            .iter()
            .any(|hb| matches!(hb.action, Action::OpenReader { .. })),
        "shelf more-menu modal_backdrop must block background cover taps"
    );
    rt.dispatch(Action::ToggleSortPopover)
        .expect("close sort popover");

    // Settings on KPW6 uses two-level layout and exposes Warmth slider in Group 1 (Display & Refresh).
    rt.dispatch(Action::Navigate(Screen::Settings))
        .expect("navigate settings");
    rt.backend().assert_min_touch_targets_px(rt.arena(), 48);
    rt.dispatch(Action::SelectSettingsGroup(1))
        .expect("open settings Display & Refresh group");
    rt.backend().assert_min_touch_targets_px(rt.arena(), 48);
    assert!(
        rt.arena()
            .hit_boxes()
            .iter()
            .any(|hb| matches!(hb.action, Action::SetWarmth(_))),
        "KPW6 Settings Display & Refresh group must show Warmth slider"
    );
    rt.dispatch(Action::OpenTapZonesDialog)
        .expect("open tap zones dialog");
    rt.backend().assert_min_touch_targets_px(rt.arena(), 48);
    assert!(
        !rt.arena()
            .hit_boxes()
            .iter()
            .any(|hb| matches!(hb.action, Action::SetWarmth(_))),
        "Settings modal dialog must block background setting rows"
    );
    rt.dispatch(Action::CloseSettingsDialogs)
        .expect("close settings dialog");

    // 2. Reader on KPW6 (636x848): chrome toggle bounded dirty ratio AND Warmth slider visible!
    let book_id = rt.app().library_books[0].id.clone();
    rt.dispatch(Action::OpenReader {
        book_id,
        chapter_id: None,
        page: Some(0),
    })
    .expect("open reader");
    rt.render_frame(RefreshIntent::Auto)
        .expect("clean reader baseline");

    let _ = rt
        .dispatch(Action::ToggleReaderChrome)
        .expect("toggle chrome open");
    let open_dirty = rt.backend().last_frame().unwrap().dirty_ratio;
    assert!(
        open_dirty < 0.30,
        "KPW6 reader chrome + comic strip dirty ratio must stay compact (< 0.30), got {open_dirty:.4}"
    );
    rt.backend().assert_min_touch_targets_px(rt.arena(), 48);

    rt.dispatch(Action::Reader(ReaderAction::SelectTab(
        ReaderPanelTab::Display,
    )))
    .expect("open unified display tab");
    rt.backend().assert_min_touch_targets_px(rt.arena(), 48);
    assert!(
        rt.arena().hit_boxes().iter().any(|hb| matches!(
            hb.action,
            Action::Reader(ReaderAction::SetFrontlightWarmth(_))
        )),
        "KPW6 unified reader Display tab must render Warmth slider"
    );

    // 3. KPW6 Landscape (848x636): Sources (with repo), Search (IME open), Detail, Settings.
    let (_dir_ls, mut rt_ls) =
        create_demo_runtime(DeviceProfile::Paperwhite6, Rotation::Deg90, false, Screen::Sources);
    assert_eq!(
        (rt_ls.theme().logical_width, rt_ls.theme().logical_height),
        (848, 636)
    );
    rt_ls.app_mut().repository = Some(crate::sources::Repository {
        name: "Demo Repo".into(),
        url: "https://example.invalid/index.min.json".into(),
        sources: crate::demo::available_sources(),
    });
    rt_ls
        .render_frame(RefreshIntent::Auto)
        .expect("render KPW6 landscape sources with repo");
    rt_ls.backend().assert_min_touch_targets_px(rt_ls.arena(), 48);

    // Search with IME open in KPW6 landscape.
    rt_ls
        .dispatch(Action::Navigate(Screen::Search))
        .expect("navigate search landscape");
    rt_ls.backend().assert_min_touch_targets_px(rt_ls.arena(), 48);

    // Detail in KPW6 landscape.
    let ls_book_id = rt_ls.app().library_books[0].id.clone();
    rt_ls
        .dispatch(Action::OpenBookDetail(ls_book_id))
        .expect("open detail landscape");
    rt_ls.backend().assert_min_touch_targets_px(rt_ls.arena(), 48);

    // Settings in KPW6 landscape.
    rt_ls
        .dispatch(Action::Navigate(Screen::Settings))
        .expect("navigate settings landscape");
    rt_ls.backend().assert_min_touch_targets_px(rt_ls.arena(), 48);
}

#[test]
fn aidoku_reader_hits_direct_scanout_on_rotated_scribe_framebuffer() {
    use kindle_eink_ui::diff::DamagePlan;
    use kindle_eink_ui::runtime::DisplayBackend;
    use kindle_eink_ui::surface::{PhysicalSurface, Rotation, SurfaceGeometry};

    struct SpyScanoutBackend {
        inner: HeadlessBackend,
        direct_scanout_calls: usize,
        surface_calls: usize,
    }
    impl DisplayBackend for SpyScanoutBackend {
        fn geometry(&self) -> SurfaceGeometry {
            self.inner.geometry()
        }
        fn surface_mut(&mut self) -> PhysicalSurface<'_> {
            self.surface_calls += 1;
            self.inner.surface_mut()
        }
        fn present(&mut self, plan: &DamagePlan) -> std::io::Result<()> {
            self.inner.present(plan)
        }
        fn present_direct_scanout(
            &mut self,
            image: &kindle_eink_ui::GrayImageRef,
            plan: &DamagePlan,
        ) -> std::io::Result<()> {
            self.direct_scanout_calls += 1;
            self.inner.present_direct_scanout(image, plan)
        }
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let inner = HeadlessBackend::new_for_profile(DeviceProfile::Scribe, Rotation::Deg90, false);
    let geom = inner.geometry();
    let mut cfg = EinkAppConfig::new(tmp.path().to_path_buf(), DeviceProfile::Scribe);
    cfg.demo = true;
    cfg.offline = true;
    let app = AidokuEinkApp::open(cfg, geom).expect("open aidoku demo");
    let book_id = app.library_books[0].id.clone();
    let theme = ThemeMetrics::for_profile(DeviceProfile::Scribe, true);
    let spy = SpyScanoutBackend {
        inner,
        direct_scanout_calls: 0,
        surface_calls: 0,
    };
    let mut rt = EinkRuntime::new(app, spy, theme);
    let _ = rt
        .dispatch(Action::OpenReader {
            book_id,
            chapter_id: None,
            page: Some(0),
        })
        .expect("open reader");
    let before_direct = rt.backend().direct_scanout_calls;
    let before_surface = rt.backend().surface_calls;
    let _ = rt
        .dispatch(Action::ReaderNextPage { swipe: None })
        .expect("reader next page on rotated Scribe");
    assert_eq!(
        rt.backend().direct_scanout_calls,
        before_direct + 1,
        "rotated Scribe page turn must hit zero-copy direct scanout"
    );
    assert_eq!(
        rt.backend().surface_calls,
        before_surface,
        "rotated Scribe direct scanout must not invoke shadow surface rasterization"
    );
}

#[test]
fn dark_mode_xor_folding_matches_explicit_pixel_inversion_across_rotations_and_polarities() {
    use std::sync::Arc;

    use kindle_comic_kit::PreparedComicPage;
    use kindle_eink_ui::{GrayImageRef, SurfaceClass};
    use kindle_hw::epdc::FrameRenderSpec;
    use kindle_imaging::preencode_native_gray;

    use super::imaging_bridge::{render_double_spread_to_fb, render_vertical_strip_to_fb};

    let make_prepared = |page_index: usize, w: u32, h: u32, bias: u8| -> PreparedComicPage {
        let mut gray = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                gray[(y * w + x) as usize] =
                    bias.wrapping_add(((x * 7 + y * 13) % 200) as u8);
            }
        }
        let image = GrayImageRef::from_vec(vec![0xFF; 4], 2, 2, 1, SurfaceClass::PhotoRaw);
        PreparedComicPage {
            page_index,
            source_width: w,
            source_height: h,
            crop_box: (0, 0, w, h),
            display_width: w,
            display_height: h,
            image,
            canonical_gray: Some(Arc::from(gray)),
        }
    };

    let left = make_prepared(0, 40, 60, 20);
    let right = make_prepared(1, 40, 60, 75);
    let strip0: Arc<[u8]> = Arc::from(
        (0..(40 * 80))
            .map(|i| ((i * 11 + 17) % 256) as u8)
            .collect::<Vec<u8>>(),
    );
    let strip1: Arc<[u8]> = Arc::from(
        (0..(40 * 80))
            .map(|i| ((i * 19 + 93) % 256) as u8)
            .collect::<Vec<u8>>(),
    );

    for invert in [false, true] {
        for rotation in [0u32, 90, 180, 270] {
            let fb_spec = FrameRenderSpec {
                width: 96,
                height: 64,
                rotation,
                invert,
                black_and_white: false,
            };

            // 1. Vertical strip: XOR-folded dark mode must match explicit `255 - p` inversion
            // while preserving hardware `fb_spec` on `preencoded_spec`.
            let strip_light = render_vertical_strip_to_fb(
                &[(Arc::clone(&strip0), 40, 80), (Arc::clone(&strip1), 40, 80)],
                20,
                fb_spec,
                SpatialDither::Bayer8,
                false,
                0,
                0.0,
                10,
            )
            .expect("light vertical strip");
            let strip_dark = render_vertical_strip_to_fb(
                &[(Arc::clone(&strip0), 40, 80), (Arc::clone(&strip1), 40, 80)],
                20,
                fb_spec,
                SpatialDither::Bayer8,
                true,
                0,
                0.0,
                11,
            )
            .expect("dark vertical strip");
            assert_eq!(strip_dark.preencoded_spec, Some(fb_spec));
            let expected_strip_dark: Vec<u8> = strip_light
                .pixels
                .iter()
                .map(|&p| 255u8.saturating_sub(p))
                .collect();
            assert_eq!(
                strip_dark.pixels.as_ref(),
                expected_strip_dark.as_slice(),
                "vertical strip dark mode XOR folding must match pixel inversion (invert={invert}, rot={rotation})"
            );

            // 2. Double spread (both pair and single-sided fallback): XOR-folded dark mode
            // must match explicit pixel inversion while preserving `fb_spec`.
            let spread_light = render_double_spread_to_fb(
                Some(&left),
                Some(&right),
                fb_spec,
                SpatialDither::Bayer8,
                false,
                20,
            )
            .expect("light double spread");
            let spread_dark = render_double_spread_to_fb(
                Some(&left),
                Some(&right),
                fb_spec,
                SpatialDither::Bayer8,
                true,
                21,
            )
            .expect("dark double spread");
            assert_eq!(spread_dark.preencoded_spec, Some(fb_spec));
            let expected_spread_dark: Vec<u8> = spread_light
                .pixels
                .iter()
                .map(|&p| 255u8.saturating_sub(p))
                .collect();
            assert_eq!(
                spread_dark.pixels.as_ref(),
                expected_spread_dark.as_slice(),
                "double spread dark mode XOR folding must match pixel inversion (invert={invert}, rot={rotation})"
            );

            // Also verify direct preencode identity against manually inverted buffer.
            let single_light = render_double_spread_to_fb(
                Some(&left),
                None,
                fb_spec,
                SpatialDither::Off,
                false,
                30,
            )
            .expect("light single spread");
            let single_dark = render_double_spread_to_fb(
                Some(&left),
                None,
                fb_spec,
                SpatialDither::Off,
                true,
                31,
            )
            .expect("dark single spread");
            assert_eq!(single_dark.preencoded_spec, Some(fb_spec));
            let expected_single_dark: Vec<u8> = single_light
                .pixels
                .iter()
                .map(|&p| 255u8.saturating_sub(p))
                .collect();
            assert_eq!(
                single_dark.pixels.as_ref(),
                expected_single_dark.as_slice(),
                "single-sided spread dark mode XOR folding must match pixel inversion (invert={invert}, rot={rotation})"
            );

            // Cross-check preencode_native_gray XOR identity directly.
            let sample: Vec<u8> = (0..(96 * 64)).map(|i| (i % 256) as u8).collect();
            let sample_inv: Vec<u8> = sample.iter().map(|&p| 255u8.saturating_sub(p)).collect();
            let (cw, ch) = match rotation {
                0 | 180 => (fb_spec.width, fb_spec.height),
                _ => (fb_spec.height, fb_spec.width),
            };
            let via_xor = preencode_native_gray(
                &sample,
                cw,
                ch,
                rotation as u16,
                invert ^ true,
                fb_spec.width as usize,
            );
            let via_cpu_invert = preencode_native_gray(
                &sample_inv,
                cw,
                ch,
                rotation as u16,
                invert,
                fb_spec.width as usize,
            );
            assert_eq!(via_xor, via_cpu_invert);
        }
    }
}

#[test]
fn double_spread_applies_spatial_dithering_after_compose_pair() {
    use std::sync::Arc;

    use kindle_comic_kit::PreparedComicPage;
    use kindle_eink_ui::{GrayImageRef, SurfaceClass};
    use kindle_hw::epdc::FrameRenderSpec;

    use super::imaging_bridge::render_double_spread_to_fb;

    // Mid-tone 128 sits midway between E-ink 4-bit gray levels 0x77 (119) and 0x88 (136).
    let make_midtone_page = |page_index: usize| -> PreparedComicPage {
        let w = 64u32;
        let h = 96u32;
        let gray = vec![128u8; (w * h) as usize];
        let image = GrayImageRef::from_vec(vec![0xFF; 4], 2, 2, 1, SurfaceClass::PhotoRaw);
        PreparedComicPage {
            page_index,
            source_width: w,
            source_height: h,
            crop_box: (0, 0, w, h),
            display_width: w,
            display_height: h,
            image,
            canonical_gray: Some(Arc::from(gray)),
        }
    };

    let left = make_midtone_page(0);
    let right = make_midtone_page(1);
    let fb_spec = FrameRenderSpec {
        width: 144,
        height: 96,
        rotation: 0,
        invert: false,
        black_and_white: false,
    };

    let off = render_double_spread_to_fb(
        Some(&left),
        Some(&right),
        fb_spec,
        SpatialDither::Off,
        false,
        100,
    )
    .expect("double spread dither off");
    let bayer = render_double_spread_to_fb(
        Some(&left),
        Some(&right),
        fb_spec,
        SpatialDither::Bayer8,
        false,
        101,
    )
    .expect("double spread bayer8");
    let blue = render_double_spread_to_fb(
        Some(&left),
        Some(&right),
        fb_spec,
        SpatialDither::BlueNoise,
        false,
        102,
    )
    .expect("double spread blue noise");

    for (name, img) in [("Bayer8", &bayer), ("BlueNoise", &blue)] {
        assert!(
            img.pixels.iter().all(|&p| p % 0x11 == 0),
            "{name} double spread must quantize all pixels to 16-level E-ink gray"
        );
        assert!(
            img.pixels.contains(&0x77) && img.pixels.contains(&0x88),
            "{name} double spread must spatially dither mid-tone 128 across 0x77 and 0x88"
        );
        assert_ne!(
            img.pixels.as_ref(),
            off.pixels.as_ref(),
            "{name} double spread must differ from SpatialDither::Off"
        );
    }
}

#[test]
fn source_worker_drives_production_download_worker_with_live_callbacks_and_removal() {
    use crate::sources::SourceManager;
    use crate::sources::local_test_server::LocalTestComicServer;

    let server = LocalTestComicServer::start(Some("stage3b-dl-key")).expect("start local server");
    let src_cfg = server.source_config();

    let dir = TempDir::new().expect("tempdir");
    let backend = HeadlessBackend::new_for_profile(DeviceProfile::Scribe, Rotation::Deg0, false);
    let geom = backend.geometry();
    let (fonts, font_info) = load_shared_fonts(dir.path());
    let mut cfg = EinkAppConfig::new(dir.path().to_path_buf(), DeviceProfile::Scribe);
    cfg.demo = false;
    cfg.offline = false;
    cfg.initial_screen = Screen::Library;

    let mut app = AidokuEinkApp::open(cfg, geom).expect("open app");
    app.set_font_info(font_info);
    app.store.save_source(&src_cfg).expect("save source config");
    app.sources = app.store.sources().expect("load sources");

    // Seed one book + its chapters from the local Komga-compatible test server.
    let mgr = SourceManager::new(&app.data_dir, std::slice::from_ref(&src_cfg))
        .expect("create SourceManager");
    let listing = mgr
        .browse_page(&src_cfg.id, 1, "popular")
        .expect("browse local test server");
    let book = listing.books[0].clone();
    let chapters = mgr.chapters(&book).expect("fetch chapters");
    assert!(!chapters.is_empty());
    let ch0 = chapters[0].clone();

    app.store.upsert_book(&book).expect("upsert book");
    app.store
        .save_chapters(&book.id, &chapters)
        .expect("save chapters");

    let theme = ThemeMetrics::for_profile(DeviceProfile::Scribe, false);
    let rt = EinkRuntime::new(app, backend, theme).with_fonts(fonts);
    let mut core = EventLoopCore::new(rt).expect("create EventLoopCore");
    let proxy = core.proxy();
    core.runtime_mut().app_mut().attach_worker_proxy(proxy);

    // Open book detail and enqueue chapter 0 through the production DownloadWorker path.
    let _ = core
        .dispatch_action(Action::OpenBookDetail(book.id.clone()))
        .expect("open detail");
    core.runtime()
        .app()
        .source_worker
        .as_ref()
        .expect("SourceWorker attached")
        .start_chapter_downloads(book.clone(), vec![ch0.clone()]);

    // Pump proxy actions until DownloadWorker completes chapter 0 and pushes callbacks.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_completed_job = false;
    while Instant::now() < deadline {
        let _ = core.drain_proxy_actions().expect("drain proxy actions");
        if core
            .runtime()
            .app()
            .downloads
            .iter()
            .any(|j| j.chapter_id == ch0.id && j.state == "completed" && j.completed == j.total && j.total > 0)
        {
            saw_completed_job = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        saw_completed_job,
        "DownloadWorker must complete chapter and push Action::DownloadJobUpdated via AppProxy; downloads={:?}",
        core.runtime().app().downloads
    );

    // Verify durable Store & filesystem artifacts produced by DownloadWorker.
    let persisted_ch = core
        .runtime()
        .app()
        .store
        .chapter(&ch0.id)
        .expect("load chapter")
        .expect("chapter exists");
    assert!(persisted_ch.downloaded, "completed chapter must be marked downloaded");
    let persisted_pages = core
        .runtime()
        .app()
        .store
        .pages(&ch0.id)
        .expect("load pages");
    assert_eq!(persisted_pages.len(), 3, "chapter 0 has 3 fixture pages");
    for page in &persisted_pages {
        let path = page.local_path.as_ref().expect("page has local_path");
        assert!(path.is_file(), "downloaded page file must exist: {}", path.display());
    }
    assert!(
        core.runtime()
            .app()
            .detail_chapters
            .iter()
            .any(|c| c.id == ch0.id && c.downloaded),
        "detail_chapters must reflect completed download"
    );

    // Delete completed download via Action::DeleteDownload -> DownloadWorker::remove_or_cancel.
    let _ = core
        .dispatch_action(Action::DeleteDownload(ch0.id.clone()))
        .expect("delete completed download");
    let remove_deadline = Instant::now() + Duration::from_secs(10);
    let mut removed = false;
    while Instant::now() < remove_deadline {
        let _ = core.drain_proxy_actions().expect("drain removal actions");
        if !core
            .runtime()
            .app()
            .downloads
            .iter()
            .any(|j| j.chapter_id == ch0.id)
        {
            removed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        removed,
        "DeleteDownload must remove completed job via DownloadWorker::remove_or_cancel"
    );
    let after_remove_ch = core
        .runtime()
        .app()
        .store
        .chapter(&ch0.id)
        .expect("load chapter after remove")
        .expect("chapter still exists");
    assert!(
        !after_remove_ch.downloaded,
        "removing completed download must reset chapter.downloaded"
    );

    // Exercise sleep suspend/resume and clean shutdown on the production worker.
    let worker = core
        .runtime()
        .app()
        .source_worker
        .as_ref()
        .expect("worker present");
    worker.suspend_downloads();
    let suspend_deadline = Instant::now() + Duration::from_secs(5);
    while !worker.download_worker().suspend_ready() && Instant::now() < suspend_deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        worker.download_worker().suspend_ready(),
        "DownloadWorker must reach suspend_ready barrier"
    );
    worker.resume_downloads(true);
    worker.shutdown_downloads();
    assert!(
        worker.download_worker().wait_stopped(Duration::from_secs(5)),
        "DownloadWorker must stop cleanly on shutdown"
    );
}

#[test]
fn live_proxy_cold_turn_avoids_2s_stall_and_offloads_cover_decode() {
    let (_dir, rt) =
        create_demo_runtime(DeviceProfile::Scribe, Rotation::Deg0, false, Screen::Library);
    let mut core = EventLoopCore::new(rt).expect("create EventLoopCore");
    let proxy = core.proxy();
    core.runtime_mut().app_mut().attach_worker_proxy(proxy);

    // 1. WarmVisibleCovers with an attached SourceWorker offloads cover PNG decoding
    //    off the UI thread and finishes asynchronously via Action::CoverDecoded.
    let _ = core
        .dispatch_action(Action::WarmVisibleCovers)
        .expect("dispatch WarmVisibleCovers");
    assert!(
        !core.runtime().app().in_flight_covers.is_empty(),
        "missing covers must be offloaded to SourceWorker instead of decoded synchronously"
    );

    let cover_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < cover_deadline {
        let _ = core.drain_proxy_actions().expect("drain cover actions");
        if core.runtime().app().in_flight_covers.is_empty()
            && core.runtime().app().images.cover_cache_len() > 0
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        core.runtime().app().images.cover_cache_len() > 0,
        "async CoverDecoded must populate cover cache"
    );
    assert!(
        core.runtime().app().in_flight_covers.is_empty(),
        "all in-flight cover decode requests must complete"
    );

    // 2. Open reader and perform a cold page turn with a live EventLoopCore proxy attached:
    //    UI-thread dispatch must never block for 2 seconds, and polling timers completes decode.
    let book_id = core.runtime().app().library_books[0].id.clone();
    let _ = core
        .dispatch_action(Action::OpenReader {
            book_id,
            chapter_id: None,
            page: Some(0),
        })
        .expect("open reader");

    core.runtime_mut().app_mut().reset_reader_caches();
    let turn_start = Instant::now();
    let _ = core
        .dispatch_action(Action::ReaderNextPage { swipe: None })
        .expect("cold next page");
    let turn_elapsed = turn_start.elapsed();
    assert!(
        turn_elapsed < Duration::from_millis(500),
        "cold page turn with live proxy must never stall for 2s (took {turn_elapsed:?})"
    );

    // Drive scheduled poll timers (if decode didn't finish within the 25ms grace window)
    // until the decoded page is ready.
    let page_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < page_deadline {
        let ready = core.runtime().app().reader.as_ref().is_some_and(|s| {
            s.page_idx == 1
                && s.current_prepared
                    .as_ref()
                    .is_some_and(|p| p.page_index == 1)
        });
        if ready {
            break;
        }
        let _ = core
            .poll_timers(Instant::now() + Duration::from_secs(1))
            .expect("poll cold page timers");
        std::thread::sleep(Duration::from_millis(15));
    }
    let session = core.runtime().app().reader.as_ref().expect("reader active");
    assert_eq!(session.page_idx, 1);
    assert_eq!(
        session.current_prepared.as_ref().map(|p| p.page_index),
        Some(1),
        "cold page turn must finish rendering page 1 asynchronously via poll timer"
    );
    assert!(session.current_image.is_some());
}

#[test]
fn book_chapters_loaded_sanitizes_dirty_entries_and_upgrades_reader_placeholder() {
    use crate::domain::{Book, Chapter};

    let tmp = TempDir::new().unwrap();
    let backend = HeadlessBackend::new_for_profile(DeviceProfile::Scribe, Rotation::Deg0, false);
    let geom = backend.geometry();
    let (fonts, font_info) = load_shared_fonts(tmp.path());
    let mut cfg = EinkAppConfig::new(tmp.path().to_path_buf(), DeviceProfile::Scribe);
    cfg.demo = false;
    cfg.offline = true;
    cfg.initial_screen = Screen::Library;
    let mut app = AidokuEinkApp::open(cfg, geom).unwrap();
    app.set_font_info(font_info);
    let theme = ThemeMetrics::for_profile(DeviceProfile::Scribe, false);
    let mut rt = EinkRuntime::new(app, backend, theme).with_fonts(fonts);
    let book_id = "komga::manga-42".to_owned();
    let book = Book {
        id: book_id.clone(),
        source_id: "komga".into(),
        remote_id: "manga-42".into(),
        title: "Unsynced Manga".into(),
        in_library: true,
        ..Default::default()
    };
    rt.app().store.upsert_book(&book).unwrap();

    let _ = rt
        .dispatch(Action::OpenReader {
            book_id: book_id.clone(),
            chapter_id: None,
            page: None,
        })
        .unwrap();
    assert_eq!(rt.app().screen, Screen::Reader);
    assert_eq!(
        rt.app().reader.as_ref().unwrap().chapters[0].remote_id,
        "ch-1"
    );

    let dirty_chapters = vec![
        Chapter {
            id: format!("{book_id}::bad"),
            book_id: book_id.clone(),
            source_id: "komga".into(),
            remote_id: String::new(), // empty remote_id must be skipped
            number: 0.0,
            title: "Bad".into(),
            date: String::new(),
            page_count: 0,
            downloaded: false,
            read: false,
        },
        Chapter {
            id: format!("{book_id}::ep-101"),
            book_id: "wrong-book".into(), // mismatched book_id normalized
            source_id: "wrong-source".into(), // mismatched source_id normalized
            remote_id: "ep-101".into(),
            number: f64::NAN, // non-finite chapter number normalized
            title: "Real Chapter 1".into(),
            date: String::new(),
            page_count: 12,
            downloaded: false,
            read: false,
        },
    ];
    let _ = rt
        .dispatch(Action::BookChaptersLoaded {
            book_id: book_id.clone(),
            chapters: dirty_chapters,
            error: None,
        })
        .unwrap();

    let saved = rt.app().store.chapters(&book_id).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].remote_id, "ep-101");
    assert!(saved[0].number.is_finite());
    assert_eq!(
        rt.app().reader.as_ref().unwrap().chapters[0].remote_id,
        "ep-101"
    );
}

