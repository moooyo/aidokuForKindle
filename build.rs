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
];

fn prepare_bundled_fonts(output: &std::path::Path) {
    let directory = output.join("fonts");
    fs::create_dir_all(&directory).expect("Create generated font directory");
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
        let target = directory.join(name);
        if fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
            fs::write(target, bytes).expect("Write a generated font payload");
        }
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
