// SPDX-License-Identifier: GPL-2.0-or-later
//
// Embeds `assets/qutebee-debug.ico` and version metadata into the Windows executable via `winresource`.

fn main() {
    println!("cargo:rerun-if-changed=../assets/qutebee-debug.ico");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let ico_path = manifest_dir.join("../assets/qutebee-debug.ico");
        if !ico_path.is_file() {
            println!(
                "cargo:warning=Windows icon not found: {}",
                ico_path.display()
            );
            return;
        }
        let mut res = winresource::WindowsResource::new();
        res.set_icon(&ico_path.to_string_lossy());
        if let Err(e) = res.compile() {
            println!("cargo:warning=Failed to embed Windows icon: {e}");
        }
    }
}
