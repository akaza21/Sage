//! Minimal pure-std loopback RFC 6455 WebSocket client for Chrome DevTools Protocol (CDP).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::atomic::{Ordering, compiler_fence};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use url::{Host, Url};
use uuid::Uuid;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct CdpWs {
    reader: BufReader<TcpStream>,
}

impl CdpWs {
    pub(super) fn connect(ws_url: &str) -> Result<Self, String> {
        let (addr, host_hdr, pq) = parse_loopback_ws_url(ws_url)?;
        let stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT)
            .map_err(|e| format!("CDP WebSocket connect failed: {e}"))?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let mut reader = BufReader::new(stream);
        let key = STANDARD.encode(Uuid::new_v4().into_bytes());
        let expected = compute_ws_accept(&key);
        let req = format!(
            "GET {pq} HTTP/1.1\r\nHost: {host_hdr}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        let s = reader.get_mut();
        s.write_all(req.as_bytes())
            .and_then(|()| s.flush())
            .map_err(|e| format!("CDP handshake write failed: {e}"))?;
        verify_handshake(&mut reader, &expected)?;
        Ok(Self { reader })
    }

    pub(super) fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes(), false)
    }

    pub(super) fn send_text_wiped(&mut self, text: &mut String) -> Result<(), String> {
        let res = self.send_frame(0x1, text.as_bytes(), true);
        wipe_string(text);
        res
    }

    pub(super) fn recv_text(&mut self) -> Result<String, String> {
        self.recv_text_from(None)
    }

    pub(super) fn try_recv_text(&mut self, timeout: Duration) -> Result<Option<String>, String> {
        let _ = self.reader.get_ref().set_read_timeout(Some(timeout));
        let mut first = [0u8; 1];
        let read_res = self.reader.read(&mut first);
        let _ = self.reader.get_ref().set_read_timeout(Some(IO_TIMEOUT));
        match read_res {
            Ok(0) => Err("CDP WebSocket closed by browser".to_owned()),
            Ok(_) => self.recv_text_from(Some(first[0])).map(Some),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(format!("CDP read failed: {e}")),
        }
    }

    fn recv_text_from(&mut self, mut first_byte: Option<u8>) -> Result<String, String> {
        let (mut msg, mut in_text) = (Vec::new(), false);
        loop {
            let (fin, opcode, payload) = match first_byte.take() {
                Some(b0) => self.read_frame_after_first(b0)?,
                None => self.read_frame()?,
            };
            match opcode {
                0x1 if !in_text => {
                    in_text = true;
                    append_bounded(&mut msg, &payload)?;
                }
                0x0 if in_text => append_bounded(&mut msg, &payload)?,
                0x8 => {
                    let _ = self.send_frame(0x8, &[], false);
                    return Err("CDP WebSocket closed by browser".to_owned());
                }
                0x9 => {
                    self.send_frame(0xA, &payload[..payload.len().min(125)], false)?;
                    continue;
                }
                0xA => continue,
                other => return Err(format!("Unexpected WebSocket opcode 0x{other:x}")),
            }
            if fin {
                return String::from_utf8(msg).map_err(|e| format!("Bad CDP UTF-8: {e}"));
            }
        }
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8], wipe: bool) -> Result<(), String> {
        if payload.len() > MAX_FRAME_BYTES {
            return Err("Outgoing CDP frame exceeds 16 MiB cap".to_owned());
        }
        let mut head = Vec::with_capacity(14);
        head.push(0x80 | (opcode & 0x0F));
        match payload.len() {
            n if n < 126 => head.push(0x80 | n as u8),
            n if n <= u16::MAX as usize => {
                head.push(0x80 | 126);
                head.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                head.push(0x80 | 127);
                head.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        let mut mask_src = Uuid::new_v4().into_bytes();
        let mask = &mask_src[..4];
        head.extend_from_slice(mask);
        let mut masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i & 3])
            .collect();
        let s = self.reader.get_mut();
        let res = s
            .write_all(&head)
            .and_then(|()| s.write_all(&masked))
            .and_then(|()| s.flush())
            .map_err(|e| format!("CDP WebSocket write failed: {e}"));
        if wipe {
            wipe_bytes(&mut masked);
            wipe_bytes(&mut head);
            wipe_bytes(&mut mask_src);
        }
        res
    }

    fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>), String> {
        let mut h = [0u8; 2];
        self.read_exact(&mut h)?;
        self.read_frame_body(h)
    }

    fn read_frame_after_first(&mut self, first: u8) -> Result<(bool, u8, Vec<u8>), String> {
        let mut second = [0u8; 1];
        self.read_exact(&mut second)?;
        self.read_frame_body([first, second[0]])
    }

    fn read_frame_body(&mut self, h: [u8; 2]) -> Result<(bool, u8, Vec<u8>), String> {
        let (fin, opcode, masked) = (h[0] & 0x80 != 0, h[0] & 0x0F, h[1] & 0x80 != 0);
        let len: usize = match h[1] & 0x7F {
            n @ 0..=125 => usize::from(n),
            126 => {
                let mut ext = [0u8; 2];
                self.read_exact(&mut ext)?;
                usize::from(u16::from_be_bytes(ext))
            }
            _ => {
                let mut ext = [0u8; 8];
                self.read_exact(&mut ext)?;
                usize::try_from(u64::from_be_bytes(ext)).map_err(|_| "CDP length overflow")?
            }
        };
        if len > MAX_FRAME_BYTES {
            return Err(format!("CDP frame ({len} B) exceeds 16 MiB cap"));
        }
        let mut mask = [0u8; 4];
        if masked {
            self.read_exact(&mut mask)?;
        }
        let mut payload = vec![0u8; len];
        self.read_exact(&mut payload)?;
        if masked {
            payload
                .iter_mut()
                .enumerate()
                .for_each(|(i, b)| *b ^= mask[i & 3]);
        }
        Ok((fin, opcode, payload))
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), String> {
        self.reader
            .read_exact(buf)
            .map_err(|e| format!("CDP read failed: {e}"))
    }
}

pub(super) fn wipe_bytes(bytes: &mut [u8]) {
    for b in bytes {
        // SAFETY: Each reference points to valid initialized memory inside `bytes`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub(super) fn wipe_string(s: &mut String) {
    // SAFETY: Writing zero bytes preserves UTF-8 validity (ASCII NUL) before clearing.
    unsafe { wipe_bytes(s.as_bytes_mut()) };
    s.clear();
}

fn append_bounded(dst: &mut Vec<u8>, chunk: &[u8]) -> Result<(), String> {
    if dst.len().saturating_add(chunk.len()) > MAX_FRAME_BYTES {
        return Err("Reassembled CDP message exceeds 16 MiB cap".to_owned());
    }
    dst.extend_from_slice(chunk);
    Ok(())
}

fn verify_handshake(reader: &mut BufReader<TcpStream>, expected: &str) -> Result<(), String> {
    let (mut total, mut line, mut accept_ok) = (0usize, String::new(), false);
    for idx in 0.. {
        let remaining = MAX_HANDSHAKE_BYTES.saturating_sub(total);
        if remaining == 0 {
            return Err("CDP handshake headers exceed 16 KiB cap".to_owned());
        }
        line.clear();
        let n = reader
            .by_ref()
            .take(remaining as u64)
            .read_line(&mut line)
            .map_err(|e| format!("CDP handshake read: {e}"))?;
        if n == 0 {
            return Err("CDP handshake closed prematurely".to_owned());
        }
        total = total.saturating_add(n);
        if !line.ends_with('\n') && total >= MAX_HANDSHAKE_BYTES {
            return Err("CDP handshake headers exceed 16 KiB cap".to_owned());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if idx == 0 {
            if !trimmed.starts_with("HTTP/1.1 101") {
                return Err(format!("CDP upgrade rejected: {trimmed}"));
            }
            continue;
        }
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("sec-websocket-accept")
            && v.trim() == expected
        {
            accept_ok = true;
        }
    }
    accept_ok
        .then_some(())
        .ok_or_else(|| "CDP Sec-WebSocket-Accept mismatch".to_owned())
}

pub(super) fn parse_loopback_ws_url(ws_url: &str) -> Result<(SocketAddr, String, String), String> {
    let parsed = Url::parse(ws_url).map_err(|e| format!("Invalid CDP URL: {e}"))?;
    if parsed.scheme() != "ws" {
        return Err("CDP WebSocket must use ws:// scheme".to_owned());
    }
    let port = parsed
        .port()
        .filter(|&p| p != 0)
        .ok_or("CDP WebSocket URL missing non-zero port")?;
    let (addr, host_hdr) = match parsed.host() {
        Some(Host::Ipv4(ip)) if ip == Ipv4Addr::LOCALHOST => {
            (SocketAddr::from((ip, port)), format!("127.0.0.1:{port}"))
        }
        Some(Host::Ipv6(ip)) if ip == Ipv6Addr::LOCALHOST => {
            (SocketAddr::from((ip, port)), format!("[::1]:{port}"))
        }
        _ => return Err("CDP WebSocket allows only 127.0.0.1 or [::1]".to_owned()),
    };
    let pq = parsed.query().map_or_else(
        || parsed.path().to_owned(),
        |q| format!("{}?{q}", parsed.path()),
    );
    Ok((addr, host_hdr, pq))
}

fn compute_ws_accept(key: &str) -> String {
    STANDARD.encode(sha1_digest(format!("{key}{WS_GUID}").as_bytes()))
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h = [
        0x6745_2301u32,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
    for c in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, s) in w.iter_mut().take(16).enumerate() {
            *s = u32::from_be_bytes([c[4 * i], c[4 * i + 1], c[4 * i + 2], c[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c0, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c0) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c0 ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c0) | (b & d) | (c0 & d), 0x8F1B_BCDC),
                _ => (b ^ c0 ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k);
            (e, d, c0, b, a) = (d, c0, b.rotate_left(30), a, t.wrapping_add(wi));
        }
        h.iter_mut()
            .zip([a, b, c0, d, e])
            .for_each(|(s, v)| *s = s.wrapping_add(v));
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{compute_ws_accept, parse_loopback_ws_url, sha1_digest};

    #[test]
    fn sha1_vectors_and_loopback_filter() {
        let hex: String = sha1_digest(b"abc")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            compute_ws_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        assert!(parse_loopback_ws_url("ws://127.0.0.1:9222/devtools/page/1").is_ok());
        assert!(parse_loopback_ws_url("ws://[::1]:9222/devtools/page/1").is_ok());
        for bad in [
            "ws://example.com:9222/a",
            "ws://localhost:9222/a",
            "ws://192.168.1.5:9222/a",
            "wss://127.0.0.1:9222/a",
            "http://127.0.0.1:9222/a",
            "ws://127.0.0.1/a",
        ] {
            assert!(parse_loopback_ws_url(bad).is_err(), "must reject {bad}");
        }
    }
}
