use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.parent().unwrap();

    // Version comes from the app's Cargo.toml so the installer always matches.
    let root_toml = fs::read_to_string(root.join("Cargo.toml")).expect("read clipo Cargo.toml");
    let version = root_toml
        .lines()
        .find_map(|line| line.trim().strip_prefix("version = \""))
        .and_then(|rest| rest.split('"').next())
        .unwrap_or("0.0.0");
    println!("cargo:rustc-env=CLIPO_VERSION={version}");

    // Embed the built clipo.exe. Build the app first (see scripts/build-installer.ps1).
    let exe = root.join("target").join("release").join("clipo.exe");
    println!("cargo:rerun-if-changed={}", exe.display());
    if !exe.exists() {
        panic!("clipo.exe not found; run `cargo build --release` first");
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("clipo.exe");
    fs::copy(&exe, &out).expect("copy clipo.exe into OUT_DIR");

    // Window/taskbar icon for the setup and uninstaller exe.
    println!("cargo:rerun-if-changed=clipo.rc");
    println!("cargo:rerun-if-changed=assets/installer.ico");
    println!("cargo:rerun-if-changed=assets/uninstall.ico");
    let _ = embed_resource::compile("clipo.rc", embed_resource::NONE);
}
