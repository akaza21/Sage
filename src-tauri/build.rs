#![allow(
    clippy::print_stdout,
    reason = "build scripts send cargo: directives to Cargo on stdout"
)]

mod build_command_list;

fn main() {
    let commands = sage_commands();
    let allowlist = format!("pub(super) const COMMANDS: &[&str] = &{commands:?};\n");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    std::fs::write(output.join("bridge_commands.rs"), allowlist).expect("write command allowlist");
    write_main_command_permission(commands);
    let app_manifest = tauri_build::AppManifest::new().commands(commands);
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=build.rs");
        println!("cargo:rerun-if-changed=windows-app.manifest");
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
            .expect("Cargo must set CARGO_MANIFEST_DIR for the Sage build script");
        let manifest = std::path::Path::new(&manifest_dir).join("windows-app.manifest");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .app_manifest(app_manifest)
                .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
        )
        .expect("failed to build Tauri resources");
    }
    #[cfg(not(windows))]
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(app_manifest))
        .expect("failed to build Tauri resources");
}

fn sage_commands() -> &'static [&'static str] {
    println!("cargo:rerun-if-changed=src/ipc_commands.rs");
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .expect("Cargo must set CARGO_MANIFEST_DIR for the Sage build script");
    let commands = build_command_list::commands_from_checkout(std::path::Path::new(&manifest_dir))
        .expect("Sage command manifest must exactly match the handler");
    let commands = commands
        .into_iter()
        .map(|command| &*Box::leak(command.into_boxed_str()))
        .collect::<Vec<_>>();
    Box::leak(commands.into_boxed_slice())
}

fn write_main_command_permission(commands: &[&str]) {
    let mut permission = String::from(
        "# Generated from Sage's invoke handler by build.rs.\n[[set]]\nidentifier = \"main-commands\"\ndescription = \"Sage app commands for the trusted main webview.\"\npermissions = [\n",
    );
    for command in commands {
        permission.push_str(&format!("  \"allow-{}\",\n", command.replace('_', "-")));
    }
    permission.push_str("]\n");
    let path = std::path::Path::new("permissions/main-commands.toml");
    std::fs::create_dir_all(path.parent().expect("permission parent"))
        .expect("create permissions directory");
    if std::fs::read_to_string(path).ok().as_deref() != Some(permission.as_str()) {
        std::fs::write(path, permission).expect("write main command permission");
    }
}
