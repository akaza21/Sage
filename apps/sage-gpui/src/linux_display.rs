use std::ffi::{OsStr, OsString};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use gpui::GraphicalEnvironment;

const X11_TCP_PORT: u16 = 6000;
const TCP_LIMIT: Duration = Duration::from_secs(5);

pub fn reachable(environment: GraphicalEnvironment) -> Result<GraphicalEnvironment, String> {
    let is_set = |value: &&OsString| !value.is_empty();
    let wayland = environment.wayland_display.as_ref().filter(is_set);
    let x11 = environment.x11_display.as_ref().filter(is_set);
    let has_inherited_socket = std::env::var_os("WAYLAND_SOCKET").is_some();
    if wayland.is_some_and(|name| {
        let folder = environment.xdg_runtime_dir.as_ref();
        has_inherited_socket || wayland_answers(name, folder.map(PathBuf::from))
    }) {
        return Ok(environment);
    }
    if x11.is_some_and(|name| x11_answers(name)) {
        return Ok(GraphicalEnvironment {
            wayland_display: None,
            ..environment
        });
    }
    let named: Vec<_> = [("WAYLAND_DISPLAY", wayland), ("DISPLAY", x11)]
        .into_iter()
        .filter_map(|(variable, name)| Some(format!("{variable}={}", name?.to_string_lossy())))
        .collect();
    Err(if named.is_empty() {
        "It found no Wayland or X11 display. Start it from a desktop session.".into()
    } else {
        format!(
            "No display answers at {}. Start Sage from a running desktop session.",
            named.join(" or ")
        )
    })
}

fn wayland_answers(name: &OsStr, runtime_folder: Option<PathBuf>) -> bool {
    let socket = runtime_folder.unwrap_or_default().join(name);
    socket.is_absolute() && UnixStream::connect(socket).is_ok()
}

fn x11_answers(name: &OsStr) -> bool {
    let Some((host, number)) = name.to_str().and_then(parse_x11_name) else {
        return false;
    };
    let host = host.rsplit_once('/').map_or(host, |(_, host)| host);
    if matches!(host, "" | "unix") {
        let path = format!("/tmp/.X11-unix/X{number}");
        let hidden = SocketAddr::from_abstract_name(&path);
        if UnixStream::connect(&path).is_ok()
            || hidden.is_ok_and(|address| UnixStream::connect_addr(&address).is_ok())
        {
            return true;
        }
    }
    let host = if host.is_empty() { "localhost" } else { host };
    let Some(port) = X11_TCP_PORT.checked_add(number) else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (host, port).to_socket_addrs().is_ok_and(|mut addresses| {
        addresses.any(|address| TcpStream::connect_timeout(&address, TCP_LIMIT).is_ok())
    })
}

fn parse_x11_name(name: &str) -> Option<(&str, u16)> {
    let (host, screen) = name.rsplit_once(':')?;
    let number = screen.split_once('.').map_or(screen, |(number, _)| number);
    Some((host, number.parse().ok()?))
}
