//! Packs `mod/sims4friends_mod` into `OUT_DIR/sims4friends.ts4script`.
//!
//! The archive is deterministic: entries sorted by name, fixed timestamp,
//! fixed permissions, no compression. The same sources therefore always give
//! the same SHA-256, which is what peers compare (`Identity::mod_sha256`).
//!
//! Packed are all `*.py` files plus the hand-built `_autoload.pyc` stub: the
//! game only auto-imports `.pyc` entries from a script archive, and the stub
//! pulls in the package from its `.py` sources. `__pycache__` is never packed.
//!
//! On Windows the launcher also gets `sims4friends.manifest`.

use std::io::Write;
use std::path::{Path, PathBuf};

const PACKAGE: &str = "sims4friends_mod";
const STUB: &str = "_autoload.pyc";

fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("directory entry"))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let rel_name = format!("{rel}/{name}");
        if path.is_dir() {
            if name != "__pycache__" && !name.starts_with('.') {
                collect(&path, &rel_name, out);
            }
        } else if name.ends_with(".py") || (rel == PACKAGE && name == STUB) {
            out.push((rel_name, path));
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let src = manifest.join("..").join("..").join("mod").join(PACKAGE);
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", src.display());

    let windows_msvc = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc");
    if windows_msvc {
        let file = manifest.join("sims4friends.manifest");
        println!("cargo:rerun-if-changed={}", file.display());
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", file.display());
    }

    let mut files = Vec::new();
    collect(&src, PACKAGE, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        files.iter().any(|(n, _)| n == &format!("{PACKAGE}/__init__.py")),
        "{} does not look like the mod package",
        src.display()
    );
    assert!(
        files.iter().any(|(n, _)| n == &format!("{PACKAGE}/{STUB}")),
        "{STUB} is missing; without it the game never imports the mod"
    );

    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("sims4friends.ts4script");
    let file = std::fs::File::create(&out).expect("create archive");
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    for (name, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let data = std::fs::read(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        zip.start_file(name.as_str(), options).expect("start zip entry");
        zip.write_all(&data).expect("write zip entry");
    }
    zip.finish().expect("finish archive");
}
