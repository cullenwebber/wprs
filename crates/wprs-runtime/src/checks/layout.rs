use std::{ffi::OsStr, fs, path::Path};

#[test]
fn top_level_rust_sources_are_allowlisted() {
    const ALLOWED: &[&str] = &["config.rs", "dropin.rs", "ext_cli.rs", "lib.rs"];

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut unexpected = Vec::new();
    for entry in fs::read_dir(src).expect("read the server source directory") {
        let path = entry
            .expect("read the server source directory entry")
            .path();
        if path.extension() == Some(OsStr::new("rs"))
            && !ALLOWED
                .iter()
                .any(|name| path.file_name() == Some(OsStr::new(name)))
        {
            unexpected.push(path);
        }
    }
    unexpected.sort();
    assert!(
        unexpected.is_empty(),
        "unexpected top-level Rust sources in src/: {unexpected:?}"
    );
}
