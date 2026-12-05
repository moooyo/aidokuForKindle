/* Three-bucket `.text` layout for Kindle `/mnt/us` FUSE cold-start locality:
 *  1. `.text.startup_hot` (before `.text`): compact startup runtime, SQLite,
 *     Slint software renderer, text shaping, and Library Frame #1 components.
 *  2. `.text`: shared core/std/alloc/Slint core helpers.
 *  3. `.text.cold_deferred` (after `.text`): non-startup crates (WASM, TLS/HTTP,
 *     HTML/CSS, vector SVG, image codecs, CLI, non-Library UI screens) isolated
 *     at the tail so Linux's 128 KiB FUSE readahead skips them on cold boot.
 *
 * All Rust globs require a leading `_` + exact v0 length-prefixed crate name to
 * prevent accidental collisions with symbol disambiguator hashes.
 */
SECTIONS {
  .text.startup_hot : {
    *(.text.*_6aidoku*)
    *(.text.*_20slint_backend_kindle*)
    *(.text.*_9kindle_hw*)
    *(.text.*_12kindle_fonts*)
    *(.text.*_16kindle_hot_pages*)
    *(.text.*_25i_slint_renderer_software*)
    *(.text.*_12i_slint_core*)
    *(.text.*_8fontique*)
    *(.text.*_6parley*)
    *(.text.*_8harfrust*)
    *(.text.*_6skrifa*)
    *(.text.*_5swash*)
    *(.text.*_4zeno*)
    *(.text.*_10read_fonts*)
    *(.text.*_8rusqlite*)
    *(.text.sqlite3*)
    *(.text.*_13aidoku_kindle5store*)
    *(.text.*_13aidoku_kindle8platform*)
    *(.text.*_13aidoku_kindle19native_presentation*)
    *(.text.*_13aidoku_kindle12native_query*)
    *(.text.*_13aidoku_kindle12localization*)
    *(.text.*_13aidoku_kindle9hot_pages*)
    *(.text.*_13aidoku_kindle13startup_style*)
    *(.text.*_13aidoku_kindle15startup_options*)
    *(.text.*_13aidoku_kindle13startup_icons*)
    *(.text.*_13aidoku_kindle13reader_timing*)
    *(.text.*_13aidoku_kindle8resident*)
    *(.text.*_13aidoku_kindle5cache*)
    *(.text.*_13aidoku_kindle3app7startup*)
    *(.text.*_13aidoku_kindle3app4view*)
    *(.text.*InnerAppWindow*)
    *(.text.*InnerState*)
    *(.text.*InnerTheme*)
    *(.text.*InnerStrings*)
    *(.text.*InnerCommands*)
    *(.text.*InnerLibraryPage*)
    *(.text.*InnerLibraryBookCaption*)
    *(.text.*InnerStatusBar*)
    *(.text.*InnerNavigationBar*)
    *(.text.*InnerNavigationIcon*)
    *(.text.*InnerCompactPager*)
    *(.text.*InnerTab*)
    *(.text.*InnerCover*)
    *(.text.*InnerIcon*)
    *(.text.*InnerActionButton*)
    *(.text.*InnerBodyText*)
    *(.text.*InnerTitleText*)
    *(.text.*InnerCaption*)
  }
} INSERT BEFORE .text;

SECTIONS {
  .text.cold_deferred : {
    *(.text.*_5wasmi*)
    *(.text.*_10wasmi_core*)
    *(.text.*_8wasmi_ir*)
    *(.text.*_10wasmparser*)
    *(.text.*_4wast*)
    *(.text.*_7reqwest*)
    *(.text.*_10hyper_util*)
    *(.text.*_5hyper*)
    *(.text.*_6rustls*)
    *(.text.*_6webpki*)
    *(.text.*_7scraper*)
    *(.text.*_9html5ever*)
    *(.text.*_11markup5ever*)
    *(.text.*_9cssparser*)
    *(.text.*_9selectors*)
    *(.text.*_8roxmltree*)
    *(.text.*_10image_webp*)
    *(.text.*_9zune_jpeg*)
    *(.text.*_12zune_inflate*)
    *(.text.*_8fdeflate*)
    *(.text.*_11miniz_oxide*)
    *(.text.*_7zlib_rs*)
    *(.text.*_12clap_builder*)
    *(.text.*_5resvg*)
    *(.text.*_4usvg*)
    *(.text.*_9tiny_skia*)
    *(.text.*_9rustybuzz*)
    *(.text.*_10ttf_parser*)
    *(.text.*_6fontdb*)
    *(.text.*_14fontconfig_sys*)
    *(.text.*_6qrcode*)
    *(.text.*_13aidoku_kindle7sources*)
    *(.text.*_13aidoku_kindle9downloads*)
    *(.text.*_13aidoku_kindle7imaging*)
    *(.text.*_13aidoku_kindle6backup*)
    *(.text.*_13aidoku_kindle7pairing*)
    *(.text.*_13aidoku_kindle8tracking*)
    *(.text.*_13aidoku_kindle4demo*)
    *(.text.*_13aidoku_kindle3app7actions*)
    *(.text.*_13aidoku_kindle3app11diagnostics*)
    *(.text.*InnerDetailPage*)
    *(.text.*InnerReaderPage*)
    *(.text.*InnerSettingsPage*)
    *(.text.*InnerSourcesPage*)
    *(.text.*InnerSearchPage*)
    *(.text.*InnerHistoryPage*)
    *(.text.*InnerKeyboardPanel*)
    *(.text.*InnerPairingPanel*)
    *(.text.*InnerMigrationPanel*)
    *(.text.*InnerComponent_detail*)
    *(.text.*InnerComponent_reader*)
    *(.text.*InnerComponent_settings*)
    *(.text.*InnerComponent_sources*)
    *(.text.*InnerComponent_search*)
    *(.text.*InnerComponent_history*)
    *(.text.*InnerComponent_keyboard*)
    *(.text.*InnerComponent_pairing*)
    *(.text.*InnerComponent_migration*)
    *(.text.aidoku_cover_*)
    *(.text.aidoku_reader_*)
    *(.text.aidoku_find_*)
    *(.text.ring_core_*)
    *(.text.jsimd_*)
    *(.text.jpeg_*)
    *(.text.jinit_*)
  }
} INSERT AFTER .text;

/* Isolate startup-hot embedded assets ahead of `.rodata` and multi-megabyte
 * cold assets (full Noto CJK / Literata faces, Pinyin dictionary, demo art)
 * at the tail so Frame #1 hot-pages remain contiguous. */
SECTIONS {
  .rodata.startup_hot : {
    *(.rodata.startup_hot)
  }
} INSERT BEFORE .rodata;

SECTIONS {
  .rodata.cold_deferred : {
    *(.rodata.cold_deferred)
  }
} INSERT AFTER .rodata;
