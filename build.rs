use std::{env, fs, io::Read, path::PathBuf};

const BUNDLED_FONT_FILES: &[&str] = &[
    "NotoSansSC-Regular.otf",
    "NotoSansSC-Medium.otf",
    "NotoSansSC-Bold.otf",
    "NotoSerifSC-Regular.otf",
    "NotoSerifSC-Bold.otf",
    "NotoSerifSC-Black.otf",
    "Literata-Regular.ttf",
    "Literata-SemiBold.ttf",
    "Literata-Bold.ttf",
    "StartupSansSC-Regular.otf",
    "StartupSansSC-Bold.otf",
    "StartupSerifSC-Bold.otf",
    "StartupLiterata-Regular.ttf",
    "StartupLiterata-SemiBold.ttf",
    "StartupLiterata-Bold.ttf",
];

const NAV_ICON_PATHS: &[&str] = &[
    "M4 4h4v16H4zM10 4h4v16h-4zM15.6 5.2l3.9-1 3.6 14.6-3.9 1z",
    "M12 2.5a9.5 9.5 0 1 0 0 19a9.5 9.5 0 1 0 0-19zM15.8 8.2l-2.2 5.4-5.4 2.2 2.2-5.4z",
    "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13zM15.5 15.5L21 21",
    "M12 2.5a9.5 9.5 0 1 0 0 19a9.5 9.5 0 1 0 0-19zM12 6.5V12l3.5 2.5",
    "M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6zM19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.6 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.6a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z",
];

fn rasterize_svg_alpha(svg_data: &[u8], pixel_size: u32) -> Vec<u8> {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(svg_data, &options).expect("Parse startup icon SVG");
    let tree_size = tree.size();
    let sx = pixel_size as f32 / tree_size.width();
    let sy = pixel_size as f32 / tree_size.height();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_size, pixel_size)
        .expect("Allocate startup icon pixmap");
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    pixmap
        .data()
        .chunks_exact(4)
        .map(|rgba| rgba[3])
        .collect()
}

fn rasterize_path_alpha(commands: &str, logical_size: f32, stroke_width: f32, scale: u32) -> Vec<u8> {
    let scale_f = scale as f32;
    let pixel_size = (logical_size * scale_f).round() as u32;
    // Match Slint's Path::fitted_path_events: inset the 24x24 viewBox by
    // stroke_width/2 on each edge so the stroked geometry fits inside the item.
    let bounds = (logical_size - stroke_width).max(0.0) * scale_f;
    let offset = stroke_width * 0.5 * scale_f;
    let svg_scale = bounds / 24.0;
    let svg_stroke = (stroke_width * scale_f) / svg_scale;
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" \
         fill=\"none\" stroke=\"#000\" stroke-width=\"{svg_stroke}\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"{commands}\"/></svg>"
    );
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &options)
        .expect("Parse startup path icon SVG");
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_size, pixel_size)
        .expect("Allocate startup path icon pixmap");
    let transform =
        resvg::tiny_skia::Transform::from_scale(svg_scale, svg_scale).post_translate(offset, offset);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap
        .data()
        .chunks_exact(4)
        .map(|rgba| rgba[3])
        .collect()
}

fn prepare_startup_icons(output: &std::path::Path) {
    let svg_paths = [
        ("wifi", "assets/icons/wifi.svg"),
        ("sliders", "assets/icons/sliders.svg"),
        ("more", "assets/icons/more.svg"),
        ("download", "assets/icons/download.svg"),
    ];
    let mut svg_bytes = Vec::with_capacity(svg_paths.len());
    for (name, path) in svg_paths {
        println!("cargo:rerun-if-changed={path}");
        svg_bytes.push((name, fs::read(path).expect("Read startup SVG icon")));
    }

    let mut atlas = Vec::<u8>::new();
    let mut code = String::from(
        "#[derive(Clone, Copy)]\n\
         pub(crate) struct AlphaMaskSpec {\n\
             pub width: u32,\n\
             pub height: u32,\n\
             pub offset: usize,\n\
             pub len: usize,\n\
         }\n\n\
         #[derive(Clone, Copy)]\n\
         pub(crate) struct StartupIconTier {\n\
             pub wifi: AlphaMaskSpec,\n\
             pub sliders: AlphaMaskSpec,\n\
             pub more: AlphaMaskSpec,\n\
             pub download: AlphaMaskSpec,\n\
             pub pager_prev: AlphaMaskSpec,\n\
             pub pager_next: AlphaMaskSpec,\n\
             pub nav_active: [AlphaMaskSpec; 5],\n\
             pub nav_inactive: [AlphaMaskSpec; 5],\n\
         }\n\n\
         pub(crate) static STARTUP_ICON_ATLAS: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/startup_icons.bin\"));\n\n",
    );

    let mut push_mask = |size: u32, alpha: Vec<u8>| -> String {
        assert_eq!(alpha.len(), (size * size) as usize);
        let offset = atlas.len();
        let len = alpha.len();
        atlas.extend_from_slice(&alpha);
        format!("AlphaMaskSpec {{ width: {size}, height: {size}, offset: {offset}, len: {len} }}")
    };

    for (const_name, large, scale) in [
        ("TIER_SMALL_1X", false, 1u32),
        ("TIER_LARGE_1X", true, 1u32),
        ("TIER_SMALL_2X", false, 2u32),
        ("TIER_LARGE_2X", true, 2u32),
    ] {
        let wifi_size = (if large { 19 } else { 17 }) * scale;
        let button_size = (if large { 27 } else { 24 }) * scale;
        let download_size = (if large { 16 } else { 15 }) * scale;
        let pager_logical = if large { 24.0 } else { 22.0 };
        let pager_size = (pager_logical as u32) * scale;
        let nav_logical = if large { 27.0 } else { 24.0 };
        let nav_size = (nav_logical as u32) * scale;
        let nav_active_stroke = if large { 2.2 } else { 2.3 };
        let nav_inactive_stroke = if large { 1.6 } else { 1.7 };

        let wifi = push_mask(wifi_size, rasterize_svg_alpha(&svg_bytes[0].1, wifi_size));
        let sliders = push_mask(
            button_size,
            rasterize_svg_alpha(&svg_bytes[1].1, button_size),
        );
        let more = push_mask(
            button_size,
            rasterize_svg_alpha(&svg_bytes[2].1, button_size),
        );
        let download = push_mask(
            download_size,
            rasterize_svg_alpha(&svg_bytes[3].1, download_size),
        );
        let pager_prev = push_mask(
            pager_size,
            rasterize_path_alpha("M15 6l-6 6 6 6", pager_logical, 2.0, scale),
        );
        let pager_next = push_mask(
            pager_size,
            rasterize_path_alpha("M9 6l6 6-6 6", pager_logical, 2.0, scale),
        );
        let nav_active: Vec<String> = NAV_ICON_PATHS
            .iter()
            .map(|commands| {
                push_mask(
                    nav_size,
                    rasterize_path_alpha(commands, nav_logical, nav_active_stroke, scale),
                )
            })
            .collect();
        let nav_inactive: Vec<String> = NAV_ICON_PATHS
            .iter()
            .map(|commands| {
                push_mask(
                    nav_size,
                    rasterize_path_alpha(commands, nav_logical, nav_inactive_stroke, scale),
                )
            })
            .collect();

        code.push_str(&format!(
            "pub(crate) const {const_name}: StartupIconTier = StartupIconTier {{\n\
                 wifi: {wifi},\n\
                 sliders: {sliders},\n\
                 more: {more},\n\
                 download: {download},\n\
                 pager_prev: {pager_prev},\n\
                 pager_next: {pager_next},\n\
                 nav_active: [{}, {}, {}, {}, {}],\n\
                 nav_inactive: [{}, {}, {}, {}, {}],\n\
             }};\n\n",
            nav_active[0],
            nav_active[1],
            nav_active[2],
            nav_active[3],
            nav_active[4],
            nav_inactive[0],
            nav_inactive[1],
            nav_inactive[2],
            nav_inactive[3],
            nav_inactive[4],
        ));
    }

    let bin_path = output.join("startup_icons.bin");
    if fs::read(&bin_path).ok().as_deref() != Some(atlas.as_slice()) {
        fs::write(&bin_path, atlas).expect("Write pre-rasterized startup icon atlas");
    }
    let rs_path = output.join("startup_icons.rs");
    if fs::read(&rs_path).ok().as_deref() != Some(code.as_bytes()) {
        fs::write(&rs_path, code).expect("Write generated startup icon metadata");
    }
}

fn read_be_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([data[offset], data[offset + 1]])
}

fn read_be_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Extract sorted, merged inclusive Unicode codepoint ranges from an OpenType
/// font's Unicode `cmap` subtable (format 4 or format 12).
fn extract_otf_cmap_ranges(data: &[u8]) -> Vec<(u32, u32)> {
    let num_tables = read_be_u16(data, 4) as usize;
    let mut cmap_off = None;
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        if &data[rec..rec + 4] == b"cmap" {
            cmap_off = Some(read_be_u32(data, rec + 8) as usize);
            break;
        }
    }
    let cmap = cmap_off.expect("Bundled font must contain a cmap table");
    let num_subtables = read_be_u16(data, cmap + 2) as usize;
    let mut best_f12 = None;
    let mut best_f4 = None;
    for i in 0..num_subtables {
        let rec = cmap + 4 + i * 8;
        let platform = read_be_u16(data, rec);
        let encoding = read_be_u16(data, rec + 2);
        let sub_off = cmap + read_be_u32(data, rec + 4) as usize;
        let fmt = read_be_u16(data, sub_off);
        if fmt == 12 && (platform == 0 || (platform == 3 && encoding == 10)) {
            best_f12 = Some(sub_off);
        } else if fmt == 4 && ((platform == 0 && encoding == 3) || (platform == 3 && encoding == 1))
        {
            best_f4 = Some(sub_off);
        }
    }
    let mut raw: Vec<(u32, u32)> = Vec::new();
    if let Some(sub) = best_f12 {
        let num_groups = read_be_u32(data, sub + 12) as usize;
        for i in 0..num_groups {
            let g = sub + 16 + i * 12;
            let start = read_be_u32(data, g);
            let end = read_be_u32(data, g + 4);
            if start <= end {
                raw.push((start, end));
            }
        }
    } else if let Some(sub) = best_f4 {
        let seg_count = (read_be_u16(data, sub + 6) / 2) as usize;
        let end_off = sub + 14;
        let start_off = end_off + seg_count * 2 + 2;
        let delta_off = start_off + seg_count * 2;
        let range_off = delta_off + seg_count * 2;
        for i in 0..seg_count {
            let start = read_be_u16(data, start_off + i * 2);
            let end = read_be_u16(data, end_off + i * 2);
            if start == 0xFFFF && end == 0xFFFF {
                continue;
            }
            let delta = read_be_u16(data, delta_off + i * 2);
            let ro = read_be_u16(data, range_off + i * 2);
            if ro == 0 {
                for cp in start..=end {
                    if cp.wrapping_add(delta) != 0 {
                        raw.push((u32::from(cp), u32::from(cp)));
                    }
                }
            } else {
                let entry_addr = range_off + i * 2;
                for cp in start..=end {
                    let gid_addr = entry_addr + ro as usize + usize::from(cp - start) * 2;
                    let gid = read_be_u16(data, gid_addr);
                    if gid != 0 && gid.wrapping_add(delta) != 0 {
                        raw.push((u32::from(cp), u32::from(cp)));
                    }
                }
            }
        }
    } else {
        panic!("Bundled font lacks a Unicode format 4 or format 12 cmap subtable");
    }
    raw.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (start, end) in raw {
        if let Some(last) = merged.last_mut()
            && start <= last.1.saturating_add(1)
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    assert!(!merged.is_empty(), "Bundled font cmap ranges must not be empty");
    merged
}

fn prepare_bundled_fonts(output: &std::path::Path) {
    let directory = output.join("fonts");
    fs::create_dir_all(&directory).expect("Create generated font directory");
    let mut full_sans_ranges = Vec::new();
    let mut full_serif_ranges = Vec::new();
    for name in BUNDLED_FONT_FILES {
        let input = format!("assets/fonts/{name}.gz");
        println!("cargo:rerun-if-changed={input}");
        let compressed = fs::File::open(&input).expect("Read a bundled font source");
        let mut bytes = Vec::new();
        flate2::read::GzDecoder::new(compressed)
            .take(64 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .expect("Expand a bundled font at build time");
        assert!(bytes.len() <= 64 * 1024 * 1024, "Bundled font is too large");
        if *name == "NotoSansSC-Regular.otf" {
            full_sans_ranges = extract_otf_cmap_ranges(&bytes);
        } else if *name == "NotoSerifSC-Bold.otf" {
            full_serif_ranges = extract_otf_cmap_ranges(&bytes);
        }
        let target = directory.join(name);
        if fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
            fs::write(target, bytes).expect("Write a generated font payload");
        }
    }

    let manifest_path = "assets/fonts/startup-subsets-manifest.json";
    println!("cargo:rerun-if-changed={manifest_path}");
    let manifest_raw = fs::read_to_string(manifest_path)
        .expect("Read startup font subsets manifest");
    let manifest: serde_json::Value = serde_json::from_str(&manifest_raw)
        .expect("Parse startup font subsets manifest");
    let fonts = manifest["fonts"]
        .as_array()
        .expect("Startup font subsets manifest must contain a fonts array");
    let mut coverage = String::new();
    for (file, const_name) in [
        ("StartupSansSC-Regular.otf.gz", "STARTUP_SANS_REGULAR_RANGES"),
        ("StartupSansSC-Bold.otf.gz", "STARTUP_SANS_BOLD_RANGES"),
        ("StartupSerifSC-Bold.otf.gz", "STARTUP_SERIF_BOLD_RANGES"),
    ] {
        let entry = fonts
            .iter()
            .find(|item| item["file"].as_str() == Some(file))
            .unwrap_or_else(|| panic!("Missing {file} in {manifest_path}"));
        let ranges = entry["ranges"]
            .as_array()
            .unwrap_or_else(|| panic!("Missing ranges for {file}"));
        coverage.push_str(&format!("const {const_name}: &[(u32, u32)] = &[\n"));
        for pair in ranges {
            let start = pair[0].as_u64().expect("Range start") as u32;
            let end = pair[1].as_u64().expect("Range end") as u32;
            coverage.push_str(&format!("    ({start:#x}, {end:#x}),\n"));
        }
        coverage.push_str("];\n");
    }
    for (const_name, ranges) in [
        ("FULL_SANS_SC_RANGES", &full_sans_ranges),
        ("FULL_SERIF_SC_RANGES", &full_serif_ranges),
    ] {
        coverage.push_str(&format!("const {const_name}: &[(u32, u32)] = &[\n"));
        for &(start, end) in ranges {
            coverage.push_str(&format!("    ({start:#x}, {end:#x}),\n"));
        }
        coverage.push_str("];\n");
    }
    let coverage_path = output.join("startup_font_coverage.rs");
    if fs::read(&coverage_path).ok().as_deref() != Some(coverage.as_bytes()) {
        fs::write(&coverage_path, coverage).expect("Write generated startup font coverage");
    }
}

fn build_turbo_jpeg() {
    let root = "vendor/libjpeg-turbo-3.1.0";
    let dec_sources = [
        "src/jcomapi.c",
        "src/jdapimin.c",
        "src/jdapistd.c",
        "src/jdarith.c",
        "src/jdatasrc.c",
        "src/jdcoefct.c",
        "src/jdcolor.c",
        "src/jddctmgr.c",
        "src/jdhuff.c",
        "src/jdinput.c",
        "src/jdmainct.c",
        "src/jdmarker.c",
        "src/jdmaster.c",
        "src/jdmerge.c",
        "src/jdphuff.c",
        "src/jdpostct.c",
        "src/jdsample.c",
        "src/jerror.c",
        "src/jidctflt.c",
        "src/jidctfst.c",
        "src/jidctint.c",
        "src/jidctred.c",
        "src/jmemmgr.c",
        "src/jmemnobs.c",
        "src/jpeg_nbits.c",
        "src/jquant1.c",
        "src/jquant2.c",
        "src/jutils.c",
        "src/jaricom.c",
    ];
    let neon_sources = [
        "simd/arm/jdcolor-neon.c",
        "simd/arm/jdmerge-neon.c",
        "simd/arm/jdsample-neon.c",
        "simd/arm/jidctfst-neon.c",
        "simd/arm/jidctint-neon.c",
        "simd/arm/jidctred-neon.c",
    ];
    println!("cargo:rerun-if-changed=src/imaging/turbo_jpeg.c");
    println!("cargo:rerun-if-changed={root}/config/jconfig.h");
    println!("cargo:rerun-if-changed={root}/config/jconfigint.h");
    println!("cargo:rerun-if-changed={root}/config/jversion.h");
    println!("cargo:rerun-if-changed={root}/config/neon-compat.h");

    let arm_neon = env::var_os("CARGO_FEATURE_KINDLE").is_some()
        && env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux")
        && env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "arm");

    let mut build = cc::Build::new();
    build
        .include(format!("{root}/config"))
        .include(format!("{root}/src"))
        .include(format!("{root}/simd"))
        .include(format!("{root}/simd/arm"))
        .include(root)
        .define("BITS_IN_JSAMPLE", Some("8"))
        .define("NO_GETENV", None)
        .opt_level(3)
        .warnings(false);

    for rel in dec_sources {
        let path = format!("{root}/{rel}");
        println!("cargo:rerun-if-changed={path}");
        build.file(path);
    }
    if arm_neon {
        build
            .define("AIDOKU_LJT_NEON", Some("1"))
            .define("NEON_INTRINSICS", None)
            .flag("-mfpu=neon");
        if build.get_compiler().is_like_clang() {
            for feature in ["+d32", "+neon"] {
                build.flags(["-Xclang", "-target-feature", "-Xclang", feature]);
            }
        }
        for rel in neon_sources {
            let path = format!("{root}/{rel}");
            println!("cargo:rerun-if-changed={path}");
            build.file(path);
        }
    }
    build.file("src/imaging/turbo_jpeg.c");
    build.compile("aidoku_turbo_jpeg");
}

fn main() {
    build_turbo_jpeg();
    if env::var_os("CARGO_FEATURE_KINDLE").is_some()
        && env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux")
    {
        println!("cargo:rerun-if-changed=src/native_media/codec.c");
        println!("cargo:rerun-if-changed=scripts/native-codec-probe.c");
        println!("cargo:rerun-if-changed=scripts/native-codec-bench.h");
        cc::Build::new()
            .file("src/native_media/codec.c")
            .std("c11")
            .opt_level(2)
            .warnings(true)
            .compile("aidoku_jpeg_worker");
        if env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "arm") {
            println!("cargo:rerun-if-changed=src/imaging/cover_neon.c");
            // Only this object may use NEON. Rust dispatches after checking AT_HWCAP.
            let mut cover_kernels = cc::Build::new();
            cover_kernels
                .file("src/imaging/cover_neon.c")
                .std("c11")
                .opt_level(3)
                .flag("-mfpu=neon")
                .flag("-fno-fast-math")
                .flag("-ffp-contract=off");
            if cover_kernels.get_compiler().is_like_clang() {
                for feature in ["+d32", "+neon"] {
                    cover_kernels.flags(["-Xclang", "-target-feature", "-Xclang", feature]);
                }
            }
            cover_kernels.compile("aidoku_cover_neon");
        }
    }
    if env::var_os("CARGO_FEATURE_NATIVE_MEDIA_BENCH").is_some() {
        assert_eq!(
            env::var("CARGO_CFG_TARGET_OS").unwrap(),
            "linux",
            "Native media benchmarks require the designated Linux verification environment"
        );
        println!("cargo:rerun-if-changed=scripts/native-codec-probe.c");
        println!("cargo:rerun-if-changed=scripts/native-codec-bench.h");
        cc::Build::new()
            .file("scripts/native-codec-probe.c")
            .define("AIDOKU_CODEC_BENCH_LIBRARY", None)
            .std("c11")
            .opt_level(2)
            .warnings(true)
            .compile("aidoku_codec_bench");
    }
    for locale in ["zh-CN", "zh-TW", "en", "ja"] {
        println!("cargo:rerun-if-changed=assets/i18n/{locale}.json");
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    prepare_bundled_fonts(&output);
    prepare_startup_icons(&output);
    let mut i18n_tables = String::new();
    for (locale, const_name) in [
        ("zh-CN", "CATALOG_ZH_CN"),
        ("zh-TW", "CATALOG_ZH_TW"),
        ("en", "CATALOG_EN"),
        ("ja", "CATALOG_JA"),
    ] {
        let map: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(
            &fs::read(format!("assets/i18n/{locale}.json"))
                .expect("Read interface translations"),
        )
        .expect("Parse interface translations");
        let mut pairs: Vec<(String, String)> = map
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    v.as_str()
                        .expect("Translation must be text")
                        .to_owned(),
                )
            })
            .collect();
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        i18n_tables.push_str(&format!("const {const_name}: &[(&str, &str)] = &[\n"));
        for (k, v) in pairs {
            i18n_tables.push_str(&format!("    ({k:?}, {v:?}),\n"));
        }
        i18n_tables.push_str("];\n");
    }
    let i18n_tables_path = output.join("i18n_tables.rs");
    if fs::read(&i18n_tables_path).ok().as_deref() != Some(i18n_tables.as_bytes()) {
        fs::write(&i18n_tables_path, i18n_tables)
            .expect("Write generated static translation tables");
    }
    let labels: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(
        &fs::read("assets/i18n/zh-CN.json").expect("Read interface translations"),
    )
    .expect("Parse interface translations");
    let mut translations = String::from(
        "export global Strings {\n    in-out property <string> locale-code: \"zh-CN\";\n",
    );
    let mut setters = String::from(
        "pub fn apply_ui_labels(ui: &crate::ui::AppWindow) -> bool {\n\
         use slint::ComponentHandle;\n\
         let labels = ui.global::<crate::ui::Strings>();\n\
         let code = language();\n\
         if labels.get_locale_code().as_str() == code { return false; }\n",
    );
    for (key, value) in labels {
        let value = serde_json::to_string(value.as_str().expect("Translation must be text"))
            .expect("Escape interface translation");
        translations.push_str(&format!(
            "    in-out property <string> {}: {};\n",
            key.replace('_', "-"),
            value
        ));
        setters.push_str(&format!(
            "    labels.set_{key}(translate({key:?}).into());\n"
        ));
    }
    translations.push_str("}\n");
    setters.push_str("    labels.set_locale_code(code.into());\n    true\n}\n");
    fs::write(output.join("strings.slint"), translations).expect("Write generated translations");
    fs::write(output.join("translation_setters.rs"), setters)
        .expect("Write generated translation setters");
    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new()
            .with_include_paths(vec![output])
            .with_style("fluent".into()),
    )
    .expect("Compile the application interface");
}
