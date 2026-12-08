use std::{env, fs, path::PathBuf};

fn main() {
    let has_kindle_neon = env::var_os("CARGO_FEATURE_KINDLE").is_some();

    if has_kindle_neon
        && env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux")
        && env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "arm")
    {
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

    for locale in ["zh-CN", "zh-TW", "en", "ja"] {
        println!("cargo:rerun-if-changed=assets/i18n/{locale}.json");
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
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
    kindle_fonts::build_support::write_if_changed(
        &output.join("i18n_tables.rs"),
        i18n_tables.as_bytes(),
    )
    .expect("Write generated static translation tables");
}
