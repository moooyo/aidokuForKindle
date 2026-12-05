# 2026-12-06 T3-C `@kindle-ui` candidate

Paired desktop UI/UX captures on `test-env` verifying Aidoku's T3-C adoption of
the shared four-layer `@kindle-ui` kit from `kindle-dev-kit` (`70bec69`):

- `@kindle-ui/base`: `KindleTheme` (synced with `State.large-screen`,
  `State.night-mode`, and bundled fonts), `KindleSlider`, `KindleSleepScreen`.
- `@kindle-ui/reader/common`: `KindleReaderHeader`, `KindleReaderProgressBar`,
  `KindleReaderToolbar`, `KindleReaderBottomSheet`, `KindleTapZoneOverlay`,
  `KindleFrontlightPanel`.
- `@kindle-ui/reader/comic`: `ComicReadingPanel` (direction, fit mode,
  crop-borders) and `ComicPicturePanel` (refresh policy, display mode).

All earlier baseline directories (including `2026-11-14-433a1f6`) are preserved
unchanged.

## Profiles & verification

- `scribe` (Kindle Scribe, `930 x 1240` portrait / `1240 x 930` landscape): 13/13 scenes, 286/286 checks passed.
- `pw6` (Kindle Paperwhite 6, `632 x 840` portrait / `840 x 632` landscape): 13/13 scenes, 286/286 checks passed.
- `cargo test --locked`: 852 lib + 32 bin + 1 `sleep_screen_ui` integration test passed.

## Captured scenes

| Scene | Scribe (`930x1240`) | Paperwhite 6 (`632x840`) |
| --- | --- | --- |
| `reader-fullscreen` | [PNG](raw/scribe/reader-fullscreen.png) | [PNG](raw/pw6/reader-fullscreen.png) |
| `reader-controls` | [PNG](raw/scribe/reader-controls.png) | [PNG](raw/pw6/reader-controls.png) |
| `reader-next-page` | [PNG](raw/scribe/reader-next-page.png) | [PNG](raw/pw6/reader-next-page.png) |
| `reader-mode` | [PNG](raw/scribe/reader-mode.png) | [PNG](raw/pw6/reader-mode.png) |
| `reader-picture` | [PNG](raw/scribe/reader-picture.png) | [PNG](raw/pw6/reader-picture.png) |
| `reader-brightness` | [PNG](raw/scribe/reader-brightness.png) | [PNG](raw/pw6/reader-brightness.png) |
| `reader-chapters` | [PNG](raw/scribe/reader-chapters.png) | [PNG](raw/pw6/reader-chapters.png) |
| `detail-bookmarks` | [PNG](raw/scribe/detail-bookmarks.png) | [PNG](raw/pw6/detail-bookmarks.png) |
| `settings-default-direction` | [PNG](raw/scribe/settings-default-direction.png) | [PNG](raw/pw6/settings-default-direction.png) |
| `settings-frontlight-warmth` | [PNG](raw/scribe/settings-frontlight-warmth.png) | [PNG](raw/pw6/settings-frontlight-warmth.png) |
| `settings-screen-refresh` | [PNG](raw/scribe/settings-screen-refresh.png) | [PNG](raw/pw6/settings-screen-refresh.png) |
| `reader-controls-night` | [PNG](raw/scribe/reader-controls-night.png) | [PNG](raw/pw6/reader-controls-night.png) |
| `reader-landscape-controls` | [PNG](raw/scribe/reader-landscape-controls.png) | [PNG](raw/pw6/reader-landscape-controls.png) |
