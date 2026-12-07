use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
};

fn emit_slint_rerun_hints(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            emit_slint_rerun_hints(&path);
        } else if path.extension().is_some_and(|ext| ext == "slint") {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn write_if_changed(path: &Path, content: &[u8]) {
    if fs::read(path).ok().as_deref() == Some(content) {
        return;
    }
    fs::write(path, content).expect("Write generated UI artifact");
}

fn main() {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"));
    let ui_dir = manifest_dir.parent().expect("ui/ directory");
    let repo_root = ui_dir.parent().expect("repository root");

    let i18n_path = repo_root.join("assets/i18n/zh-CN.json");
    let ui_kit = repo_root.join("third_party/kindle-dev-kit/ui");

    println!("cargo:rerun-if-changed={}", i18n_path.display());
    emit_slint_rerun_hints(ui_dir);
    emit_slint_rerun_hints(&ui_kit);

    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let labels: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(
        &fs::read(&i18n_path).expect("Read interface translations"),
    )
    .expect("Parse interface translations");
    let mut translations = String::from(
        "export global Strings {\n    in-out property <string> locale-code: \"zh-CN\";\n",
    );
    for (key, value) in labels {
        let value = serde_json::to_string(value.as_str().expect("Translation must be text"))
            .expect("Escape interface translation");
        translations.push_str(&format!(
            "    in-out property <string> {}: {};\n",
            key.replace('_', "-"),
            value
        ));
    }
    translations.push_str("}\n");
    write_if_changed(&output.join("strings.slint"), translations.as_bytes());

    slint_build::compile_with_config(
        ui_dir.join("app.slint"),
        slint_build::CompilerConfiguration::new()
            .with_include_paths(vec![output])
            .with_library_paths(HashMap::from([("kindle-ui".into(), ui_kit)]))
            .with_style("fluent".into()),
    )
    .expect("Compile the application interface");
}
