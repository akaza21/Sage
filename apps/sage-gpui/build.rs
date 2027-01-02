//! Embeds platform metadata into `sage-gpui`:
//! - Windows: Win32 application icon (`IDI_ICON1` = 1) for Explorer, Taskbar, and GPUI.
//! - Windows with MSVC: an `8 MB` stack for the main thread, which draws every view (default `1 MB`).
//! - macOS: `Info.plist` (`__TEXT,__info_plist`) declaring `NSMicrophoneUsageDescription` so both
//!   packaged `.app` bundles and `cargo run` dev binaries can trigger macOS TCC microphone prompts.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=assets/icons/sage.rc");
        println!("cargo:rerun-if-changed=assets/icons/icon.ico");
        embed_resource::compile("assets/icons/sage.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        println!("cargo:rustc-link-arg-tests=/STACK:8388608");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        let plist = std::path::Path::new(&manifest_dir).join("assets/macos/Info.plist");
        println!("cargo:rerun-if-changed=assets/macos/Info.plist");
        println!(
            "cargo:rustc-link-arg-bin=sage-gpui=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist.display()
        );
    }
}
