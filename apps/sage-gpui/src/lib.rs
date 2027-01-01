//! Sage GPU-native desktop workbench binary entrypoint (`gpui` + `gpui-component`).

#[cfg(target_os = "linux")]
pub mod linux_display;
