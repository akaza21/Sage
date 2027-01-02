use sage_gpui_core::runtime::{BackendRuntime, ExternalVaultProvider};
use sage_test_support::TestTempDir;

/// The only test of this file, because it changes `PATH` for the whole process.
#[test]
fn a_password_manager_on_the_path_offers_logins_and_is_not_started_for_it() {
    let folder = TestTempDir::new("sage-vault-path");
    let started = folder.join("started");
    let (name, script) = if cfg!(windows) {
        let script = format!("@echo started > \"{}\"\r\n", started.display());
        ("op.cmd", script)
    } else {
        let script = format!("#!/bin/sh\necho started > \"{}\"\n", started.display());
        ("op", script)
    };
    let programs = folder.join("programs");
    std::fs::create_dir(&programs).unwrap();
    std::fs::write(programs.join(name), script).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::iter::once(programs).chain(std::env::split_paths(&path));
    // SAFETY: no other thread of this process runs yet.
    unsafe { std::env::set_var("PATH", std::env::join_paths(path).unwrap()) };

    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    runtime
        .set_vault_provider(ExternalVaultProvider::OnePassword)
        .unwrap();
    assert!(runtime.has_autofill_source_for_origin("https://other.example"));
    assert!(!started.exists());
}
