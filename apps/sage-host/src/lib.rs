//! Headless `sage-host` daemon, IPC transport, stdio proxy, and pairing helpers.

pub mod byte_queue;
pub mod control;
pub mod daemon;
mod daemon_client;
mod daemon_lanes;
pub mod daemon_queue;
mod daemon_rpc;
mod daemon_terminals;
mod daemon_tunnels;
mod daemon_wire;
mod daemon_writer;
mod device_access;
pub mod ipc;
mod load_watch;
pub mod lock;
pub mod pair;
pub mod share;
pub mod stdio_proxy;
mod tailscale_listener;

use std::path::PathBuf;

use sage_core::error::AppResult;
use sage_core::profile_dir::profile_dir_from_env;

pub fn resolve_profile_dir(explicit: Option<PathBuf>) -> AppResult<PathBuf> {
    if let Some(dir) = explicit {
        return Ok(dir);
    }
    Ok(profile_dir_from_env()?
        .or_else(default_os_sage_profile_dir)
        .unwrap_or_else(|| std::env::temp_dir().join("sage-profile")))
}

fn default_os_sage_profile_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("Sage").join("profile"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Sage")
                .join("profile")
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
            })
            .map(|base| base.join("sage").join("profile"))
    }
}
