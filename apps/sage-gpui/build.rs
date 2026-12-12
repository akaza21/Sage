//! Embeds the Sage Win32 application icon (`IDI_ICON1` = 1) into `sage-gpui.exe`
//! so Windows Explorer, Taskbar, and `gpui-pre-windows::load_icon()` show the Sage mark.

fn main() {
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=assets/icons/sage.rc");
        println!("cargo:rerun-if-changed=assets/icons/icon.ico");
        embed_resource::compile("assets/icons/sage.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
