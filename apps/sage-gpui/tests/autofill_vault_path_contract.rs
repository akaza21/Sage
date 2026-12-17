//! Isolated single-test binary for external-vault PATH detection (`W51-P3-9`), avoiding any
//! `std::env::set_var("PATH")` data race against concurrent tests in shared test binaries.

use sage_gpui::runtime::{BackendRuntime, ExternalVaultProvider};

#[test]
fn external_vault_on_path_exposes_autofill_without_spawning_cli() {
    let dir = std::env::temp_dir().join(format!("sage-vault-path-{}", uuid::Uuid::new_v4()));
    let ext_dir = dir.join("ext-only");
    let bin_dir = dir.join("stub-bin");
    std::fs::create_dir_all(&ext_dir).unwrap();
    std::fs::create_dir_all(&bin_dir).unwrap();
    let marker = dir.join("op-was-spawned.flag");
    if cfg!(windows) {
        let p = bin_dir.join("op.cmd");
        std::fs::write(&p, format!("@echo spawned > \"{}\"\r\n", marker.display())).unwrap();
    } else {
        let p = bin_dir.join("op");
        std::fs::write(
            &p,
            format!("#!/bin/sh\necho spawned > \"{}\"\n", marker.display()),
        )
        .unwrap();
    }
    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin_dir];
    paths.extend(std::env::split_paths(&orig_path));
    // SAFETY: single-test binary; PATH is mutated before BackendRuntime::open_in spawns any threads.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
    let ext_rt = BackendRuntime::open_in(ext_dir).unwrap();
    ext_rt
        .set_vault_provider(ExternalVaultProvider::OnePassword)
        .unwrap();
    let has_ext = ext_rt.has_autofill_source_for_origin("https://other.example");
    drop(ext_rt);
    // SAFETY: restoring original PATH in the isolated test binary.
    unsafe { std::env::set_var("PATH", orig_path) };
    assert!(
        has_ext,
        "P2-2: external vault on PATH must show autofill key icon"
    );
    assert!(
        !marker.exists(),
        "P2-2: autofill probe must never spawn external vault CLI"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
