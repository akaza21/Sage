//! Fixed local SOCKS5 proxy bound on `127.0.0.1:0` with fail-closed OS-user
//! verification, loopback-only target routing (`localhost`/`127.0.0.1`/`[::1]`),
//! zero direct fallback, and an active target cap of `8`.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::TransportError;

pub const MAX_SOCKS_TARGETS: usize = 8;
const SOCKS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

pub trait TunnelStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> TunnelStream for T {}
pub type BoxedTunnelStream = Box<dyn TunnelStream>;

pub trait LoopbackTunnelDialer: Send + Sync + 'static {
    fn dial_loopback(
        &self,
        target_port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>>;
}

struct ActiveTargetGuard {
    counter: Arc<AtomicUsize>,
}

impl ActiveTargetGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
        let mut cur = counter.load(Ordering::Acquire);
        while cur < MAX_SOCKS_TARGETS {
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    return Some(Self {
                        counter: Arc::clone(counter),
                    });
                }
                Err(next) => cur = next,
            }
        }
        None
    }
}

impl Drop for ActiveTargetGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct LocalSocks5Proxy {
    addr: SocketAddr,
    active_targets: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl LocalSocks5Proxy {
    pub async fn bind(dialer: Arc<dyn LoopbackTunnelDialer>) -> Result<Self, TransportError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let active_targets = Arc::new(AtomicUsize::new(0));
        let active_c = Arc::clone(&active_targets);

        let task = tokio::spawn(async move {
            while let Ok((stream, peer)) = listener.accept().await {
                let (d, a) = (Arc::clone(&dialer), Arc::clone(&active_c));
                tokio::spawn(async move {
                    let _ = handle_socks_client(stream, peer, addr.port(), d, a).await;
                });
            }
        });

        Ok(Self {
            addr,
            active_targets,
            task,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn active_count(&self) -> usize {
        self.active_targets.load(Ordering::Acquire)
    }
}

impl Drop for LocalSocks5Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn is_allowed_socks_target_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    trimmed.eq_ignore_ascii_case("localhost")
        || matches!(
            trimmed.parse::<IpAddr>(),
            Ok(IpAddr::V4(v4)) if v4 == Ipv4Addr::LOCALHOST && !v4.is_link_local()
        )
        || matches!(trimmed.parse::<IpAddr>(), Ok(IpAddr::V6(v6)) if v6 == Ipv6Addr::LOCALHOST)
}

async fn read_to(s: &mut TcpStream, buf: &mut [u8]) -> Result<(), ()> {
    tokio::time::timeout(SOCKS_HANDSHAKE_TIMEOUT, s.read_exact(buf))
        .await
        .map_err(|_| ())?
        .map(|_| ())
        .map_err(|_| ())
}

async fn read_exact(s: &mut TcpStream, buf: &mut [u8]) -> Result<(), ()> {
    s.read_exact(buf).await.map(|_| ()).map_err(|_| ())
}

async fn handle_socks_client(
    mut client: TcpStream,
    peer_addr: SocketAddr,
    local_port: u16,
    dialer: Arc<dyn LoopbackTunnelDialer>,
    active_targets: Arc<AtomicUsize>,
) -> Result<(), ()> {
    if peer_addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST)
        || !verify_local_socket_owner(peer_addr.port(), local_port)
    {
        return Err(());
    }

    let mut greeting = [0_u8; 2];
    read_to(&mut client, &mut greeting).await?;
    if greeting[0] != 0x05 || greeting[1] == 0 {
        return Err(());
    }
    let mut methods = vec![0_u8; greeting[1] as usize];
    read_to(&mut client, &mut methods).await?;
    if !methods.contains(&0x00) {
        let _ = client.write_all(&[0x05, 0xFF]).await;
        return Err(());
    }
    client.write_all(&[0x05, 0x00]).await.map_err(|_| ())?;

    let mut req_head = [0_u8; 4];
    read_to(&mut client, &mut req_head).await?;
    if req_head[0] != 0x05 || req_head[1] != 0x01 || req_head[2] != 0x00 {
        let _ = write_socks_reply(&mut client, 0x07, 0).await;
        return Err(());
    }

    let allowed = match req_head[3] {
        0x01 => {
            let mut ip = [0_u8; 4];
            read_exact(&mut client, &mut ip).await?;
            let v4 = Ipv4Addr::from(ip);
            !v4.is_link_local() && v4 == Ipv4Addr::LOCALHOST
        }
        0x03 => {
            let mut len = [0_u8; 1];
            read_exact(&mut client, &mut len).await?;
            let mut domain = vec![0_u8; len[0] as usize];
            read_exact(&mut client, &mut domain).await?;
            std::str::from_utf8(&domain)
                .ok()
                .is_some_and(is_allowed_socks_target_host)
        }
        0x04 => {
            let mut ip = [0_u8; 16];
            read_exact(&mut client, &mut ip).await?;
            Ipv6Addr::from(ip) == Ipv6Addr::LOCALHOST
        }
        _ => {
            let _ = write_socks_reply(&mut client, 0x08, 0).await;
            return Err(());
        }
    };

    let mut port_bytes = [0_u8; 2];
    read_exact(&mut client, &mut port_bytes).await?;
    let target_port = u16::from_be_bytes(port_bytes);

    if !allowed || target_port == 0 {
        let _ = write_socks_reply(&mut client, 0x02, 0).await;
        return Err(());
    }

    let Some(_guard) = ActiveTargetGuard::try_acquire(&active_targets) else {
        let _ = write_socks_reply(&mut client, 0x01, 0).await;
        return Err(());
    };

    let Ok(mut upstream) = dialer.dial_loopback(target_port).await else {
        let _ = write_socks_reply(&mut client, 0x05, 0).await;
        return Err(());
    };
    write_socks_reply(&mut client, 0x00, target_port)
        .await
        .map_err(|_| ())?;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

async fn write_socks_reply(stream: &mut TcpStream, rep: u8, port: u16) -> std::io::Result<()> {
    let p = port.to_be_bytes();
    stream
        .write_all(&[0x05, rep, 0x00, 0x01, 127, 0, 0, 1, p[0], p[1]])
        .await?;
    stream.flush().await
}

#[cfg(target_os = "linux")]
fn verify_local_socket_owner(client_port: u16, server_port: u16) -> bool {
    let Ok(contents) = std::fs::read_to_string("/proc/net/tcp") else {
        return false;
    };
    // SAFETY: `libc::geteuid()` is a standard POSIX query with no pointer invariants.
    let my_uid = unsafe { libc::geteuid() };
    let target_local = format!("0100007F:{client_port:04X}");
    let target_remote = format!("0100007F:{server_port:04X}");
    for line in contents.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 8
            && cols[1].eq_ignore_ascii_case(&target_local)
            && cols[2].eq_ignore_ascii_case(&target_remote)
            && let Ok(uid) = cols[7].parse::<u32>()
        {
            return uid == my_uid;
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn verify_local_socket_owner(client_port: u16, server_port: u16) -> bool {
    macos_owner::verify_loopback_tcp_owner(client_port, server_port)
}

#[cfg(windows)]
fn verify_local_socket_owner(client_port: u16, server_port: u16) -> bool {
    windows_owner::verify_loopback_tcp_owner(client_port, server_port)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn verify_local_socket_owner(_client_port: u16, _server_port: u16) -> bool {
    false
}

#[cfg(target_os = "macos")]
mod macos_owner {
    fn u32_ne(b: &[u8], o: usize) -> Option<u32> {
        Some(u32::from_ne_bytes(b.get(o..o + 4)?.try_into().ok()?))
    }
    pub(super) fn verify_loopback_tcp_owner(client_port: u16, server_port: u16) -> bool {
        let (mut len, name) = (0 as libc::size_t, c"net.inet.tcp.pcblist_n".as_ptr());
        // SAFETY: `sysctlbyname` queries size then copies `net.inet.tcp.pcblist_n` into `buf`.
        let sysctl = |p, l: &mut libc::size_t| unsafe {
            libc::sysctlbyname(name, p, l, std::ptr::null_mut(), 0)
        };
        if sysctl(std::ptr::null_mut(), &mut len) != 0 || len == 0 || len > 16 * 1024 * 1024 {
            return false;
        }
        let mut cap = len.saturating_add(4096).min(16 * 1024 * 1024);
        let mut buf = vec![0_u8; cap];
        if sysctl(buf.as_mut_ptr().cast(), &mut cap) != 0 || cap < 24 {
            return false;
        }
        buf.truncate(cap);
        // SAFETY: `libc::geteuid()` is a standard POSIX query with no pointer invariants.
        let my_uid = unsafe { libc::geteuid() };
        let Some(xig_len) = u32_ne(&buf, 0) else {
            return false;
        };
        let (mut off, mut cur_uid, mut cur_pcb) = ((xig_len as usize).max(24), None, 0_u64);
        let (cport, sport) = (client_port.to_be_bytes(), server_port.to_be_bytes());
        while let (Some(rlen), Some(rkind)) = (u32_ne(&buf, off), u32_ne(&buf, off + 4)) {
            let rlen = rlen as usize;
            let Some(rec) = (rlen >= 8).then(|| buf.get(off..off + rlen)).flatten() else {
                break;
            };
            let pcb = |o| {
                rec.get(o..o + 8)
                    .and_then(|s| s.try_into().ok())
                    .map(u64::from_ne_bytes)
                    .unwrap_or(0)
            };
            if rkind == 0x001 && rlen >= 80 {
                (cur_uid, cur_pcb) = (u32_ne(rec, 68), pcb(32));
            } else if rkind == 0x010 && rlen >= 84 {
                let matched = (rec[48] & 0x1) != 0
                    && rec[16..18] == sport
                    && rec[18..20] == cport
                    && rec[64..68] == [127, 0, 0, 1]
                    && rec[80..84] == [127, 0, 0, 1]
                    && (cur_pcb == 0 || cur_pcb == pcb(8));
                if matched {
                    return cur_uid == Some(my_uid);
                }
                (cur_uid, cur_pcb) = (None, 0);
            }
            off += rlen;
        }
        false
    }
}

#[cfg(windows)]
mod windows_owner {
    use std::{ffi::c_void, mem::size_of};
    use windows::Win32::{
        Foundation::{CloseHandle, FreeLibrary, HANDLE},
        Security::{EqualSid, GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Threading::{
                GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    };
    use windows::core::{PCSTR, PCWSTR};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MibTcpRowOwnerPid {
        dw_state: u32,
        dw_local_addr: u32,
        dw_local_port: u32,
        dw_remote_addr: u32,
        dw_remote_port: u32,
        dw_owning_pid: u32,
    }
    type GetExtendedTcpTableFn =
        unsafe extern "system" fn(*mut c_void, *mut u32, i32, u32, u32, u32) -> u32;

    pub(super) fn verify_loopback_tcp_owner(client_port: u16, server_port: u16) -> bool {
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for the current process.
        let Some(my_sid) = process_user_sid(unsafe { GetCurrentProcess() }) else {
            return false;
        };
        let Some(pid) = find_tcp_owner_pid(client_port, server_port) else {
            return false;
        };
        if pid == std::process::id() {
            return true;
        }
        // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` for `pid`.
        let Ok(proc_h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return false;
        };
        let peer_sid = process_user_sid(proc_h);
        // SAFETY: `proc_h` was opened by `OpenProcess`.
        unsafe {
            let _ = CloseHandle(proc_h);
        }
        let Some(peer_sid) = peer_sid else {
            return false;
        };
        let sid = |b: &Vec<u8>| PSID(b.as_ptr().cast_mut().cast());
        // SAFETY: both buffers hold valid initialized SIDs.
        unsafe { EqualSid(sid(&my_sid), sid(&peer_sid)).is_ok() }
    }

    fn process_user_sid(process: HANDLE) -> Option<Vec<u8>> {
        let mut token = HANDLE::default();
        // SAFETY: `process` is valid and `token` is closed before returning.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.is_err() {
            return None;
        }
        let (mut needed, mut ret) = (0_u32, 0_u32);
        let res = (|| {
            // SAFETY: queries buffer length then fills aligned `TOKEN_USER` buffer.
            let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
            if !(1..=65_536).contains(&needed) {
                return None;
            }
            let mut buf = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>())];
            let p = Some(buf.as_mut_ptr().cast());
            // SAFETY: `buf` is 8-byte aligned with `needed` writable bytes.
            unsafe { GetTokenInformation(token, TokenUser, p, needed, &mut ret) }.ok()?;
            // SAFETY: `buf` starts with `TOKEN_USER` and `sid` points inside `buf`.
            let sid = unsafe { (*(buf.as_ptr().cast::<TOKEN_USER>())).User.Sid };
            let len = (ret as usize)
                .saturating_sub(size_of::<TOKEN_USER>())
                .min(68);
            (!sid.0.is_null() && len > 0).then(|| {
                // SAFETY: `sid` is non-null and points within the `ret` initialized bytes of `buf`.
                unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), len) }.to_vec()
            })
        })();
        // SAFETY: `token` was opened above.
        unsafe {
            let _ = CloseHandle(token);
        }
        res
    }

    fn find_tcp_owner_pid(client_port: u16, server_port: u16) -> Option<u32> {
        let dll: Vec<u16> = "iphlpapi.dll\0".encode_utf16().collect();
        // SAFETY: `dll` is NUL-terminated UTF-16.
        let module = unsafe { LoadLibraryW(PCWSTR(dll.as_ptr())) }.ok()?;
        // SAFETY: `module` is valid and proc name is NUL-terminated.
        let sym = unsafe { GetProcAddress(module, PCSTR(c"GetExtendedTcpTable".as_ptr().cast())) };
        let res = (|| {
            // SAFETY: signature matches Win32 `GetExtendedTcpTable`.
            let get_table: GetExtendedTcpTableFn = unsafe { std::mem::transmute(sym?) };
            let mut size = 0_u32;
            // SAFETY: `p` is null or `size` bytes writable; AF_INET=2, TCP_TABLE_OWNER_PID_ALL=5.
            let query = |p: *mut c_void, sz: &mut u32| unsafe { get_table(p, sz, 0, 2, 5, 0) };
            if query(std::ptr::null_mut(), &mut size) != 122
                || !(4..=4 * 1024 * 1024).contains(&size)
            {
                return None;
            }
            let mut buf = vec![0_u8; size as usize];
            if query(buf.as_mut_ptr().cast(), &mut size) != 0 {
                return None;
            }
            let n = u32::from_ne_bytes(buf[..4].try_into().ok()?) as usize;
            let rsz = size_of::<MibTcpRowOwnerPid>();
            let lo = u32::from_ne_bytes([127, 0, 0, 1]);
            let (cp, sp) = (
                u32::from(client_port.to_be()),
                u32::from(server_port.to_be()),
            );
            (0..n).find_map(|i| {
                let off = 4 + i * rsz;
                // SAFETY: bounds checked; unaligned read handles packed alignment.
                let r = (off + rsz <= buf.len()).then(|| unsafe {
                    buf.as_ptr()
                        .add(off)
                        .cast::<MibTcpRowOwnerPid>()
                        .read_unaligned()
                })?;
                (r.dw_local_addr == lo
                    && r.dw_remote_addr == lo
                    && (r.dw_local_port & 0xFFFF) == cp
                    && (r.dw_remote_port & 0xFFFF) == sp)
                    .then_some(r.dw_owning_pid)
            })
        })();
        // SAFETY: `module` was loaded by `LoadLibraryW`.
        unsafe {
            let _ = FreeLibrary(module);
        }
        res
    }
}
