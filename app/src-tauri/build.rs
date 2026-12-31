use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn ensure_placeholder_ui(manifest_dir: &Path) {
    let dist_dir = manifest_dir.join("../ui/dist");
    let index_html = dist_dir.join("index.html");
    if !index_html.exists() {
        fs::create_dir_all(&dist_dir).expect("create placeholder ../ui/dist");
        fs::write(
            &index_html,
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Agemir Assistant</title></head><body>Agemir Assistant UI placeholder</body></html>\n",
        )
        .expect("write placeholder ../ui/dist/index.html");
    }
}

fn ensure_debug_sidecar_stub(manifest_dir: &Path) {
    let target = env::var("TARGET").expect("TARGET env var set by Cargo");
    let ext = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    let binaries_dir = manifest_dir.join("binaries");
    let sidecar_path: PathBuf = binaries_dir.join(format!("emi-agent-{target}{ext}"));
    if sidecar_path.exists() {
        return;
    }

    fs::create_dir_all(&binaries_dir).expect("create binaries directory for debug sidecar stub");
    let stub = if target.contains("windows") {
        b"" as &[u8]
    } else {
        b"#!/bin/sh\necho '{\"type\":\"final\",\"ok\":false,\"say\":\"stub\",\"error\":\"emi-agent sidecar not staged\"}'\nexit 1\n"
    };
    fs::write(&sidecar_path, stub).expect("write debug sidecar stub");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&sidecar_path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&sidecar_path, perms).expect("chmod debug sidecar stub");
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=tauri.windows.conf.json");
    println!("cargo:rerun-if-changed=capabilities/default.json");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let profile = env::var("PROFILE").unwrap_or_default();
    if profile == "debug" {
        ensure_placeholder_ui(&manifest_dir);
        ensure_debug_sidecar_stub(&manifest_dir);
    }

    tauri_build::build();
}
