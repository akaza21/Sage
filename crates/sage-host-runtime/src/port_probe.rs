//! Bounded loopback dev-server port probe (capped at 32 ports).

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::time::Duration;

use sage_host_protocol::event::ListeningPort;
use tokio::net::TcpStream;

pub const MAX_DEV_PORTS: usize = 32;

const CANDIDATE_DEV_PORTS: [u16; MAX_DEV_PORTS] = [
    3000, 3001, 3002, 3030, 4000, 4173, 4200, 4321, 5000, 5001, 5173, 5174, 5432, 6006, 6379, 7000,
    7777, 8000, 8001, 8008, 8080, 8081, 8443, 8787, 8888, 9000, 9001, 9090, 9222, 9229, 1313, 1420,
];

pub async fn list_dev_ports() -> Vec<ListeningPort> {
    #[cfg(target_os = "linux")]
    if let Some(ports) = probe_proc_net_tcp() {
        return ports;
    }

    let mut set = tokio::task::JoinSet::new();
    for port in CANDIDATE_DEV_PORTS {
        set.spawn(async move {
            let addr: SocketAddr = ([127, 0, 0, 1], port).into();
            let res =
                tokio::time::timeout(Duration::from_millis(45), TcpStream::connect(addr)).await;
            matches!(res, Ok(Ok(_))).then_some(port)
        });
    }
    let mut found = BTreeSet::new();
    while let Some(res) = set.join_next().await {
        if let Ok(Some(port)) = res {
            found.insert(port);
        }
    }
    found
        .into_iter()
        .take(MAX_DEV_PORTS)
        .map(|port| ListeningPort {
            port,
            addr: format!("127.0.0.1:{port}"),
            pid: None,
            process_name: None,
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn probe_proc_net_tcp() -> Option<Vec<ListeningPort>> {
    let mut found = BTreeSet::new();
    let v4 = std::fs::read_to_string("/proc/net/tcp").ok()?;
    collect_proc_ports(&v4, false, &mut found);
    if let Ok(v6) = std::fs::read_to_string("/proc/net/tcp6") {
        collect_proc_ports(&v6, true, &mut found);
    }
    Some(
        found
            .into_iter()
            .take(MAX_DEV_PORTS)
            .map(|(port, is_v6)| ListeningPort {
                port,
                addr: if is_v6 {
                    format!("[::1]:{port}")
                } else {
                    format!("127.0.0.1:{port}")
                },
                pid: None,
                process_name: None,
            })
            .collect(),
    )
}

#[cfg(target_os = "linux")]
fn collect_proc_ports(contents: &str, is_v6: bool, out: &mut BTreeSet<(u16, bool)>) {
    for line in contents.lines().skip(1) {
        if out.len() >= MAX_DEV_PORTS {
            break;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 || cols[3] != "0A" {
            continue;
        }
        let Some((ip_hex, port_hex)) = cols[1].split_once(':') else {
            continue;
        };
        let is_loopback = if is_v6 {
            ip_hex == "00000000000000000000000001000000"
        } else {
            ip_hex == "0100007F"
        };
        if !is_loopback {
            continue;
        }
        if let Ok(port) = u16::from_str_radix(port_hex, 16)
            && port > 0
        {
            out.insert((port, is_v6));
        }
    }
}
