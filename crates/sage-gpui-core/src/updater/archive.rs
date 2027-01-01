//! Bounded `.zip` and `.tar.gz` extraction for Sage desktop update packages.

use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::{DeflateDecoder, GzDecoder};
use sha2::{Digest as _, Sha256};

use super::{UpdateError, hex_lower};

pub(crate) const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;
const COPY_BUF_BYTES: usize = 64 * 1024;

pub fn is_safe_staged_filename(raw_entry: &str, binary_name: &str) -> Option<String> {
    if raw_entry.ends_with('/') || raw_entry.contains('\0') || raw_entry.contains('\\') {
        return None;
    }
    let trimmed = raw_entry.trim_start_matches("./");
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.contains(':') {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return None;
    }
    let file_name = *parts.last()?;
    if !file_name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return None;
    }
    if file_name == binary_name || file_name.starts_with("sage-host-") {
        Some(file_name.to_owned())
    } else {
        None
    }
}

pub fn extract_archive(
    archive_path: &Path,
    dest_dir: &Path,
    binary_name: &str,
    is_zip: bool,
    cancel: &AtomicBool,
) -> Result<(), UpdateError> {
    if is_zip {
        extract_zip(archive_path, dest_dir, binary_name, cancel)
    } else {
        extract_tar_gz(archive_path, dest_dir, binary_name, cancel)
    }
}

pub(crate) fn copy_bounded(
    mut reader: impl io::Read,
    out_path: &Path,
    cancel: &AtomicBool,
) -> Result<(), UpdateError> {
    let mut out = File::create(out_path)?;
    let mut buf = [0u8; COPY_BUF_BYTES];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            drop(out);
            let _ = fs::remove_file(out_path);
            return Err(UpdateError::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_UPDATE_BYTES {
            drop(out);
            let _ = fs::remove_file(out_path);
            return Err(UpdateError::InvalidArchive(
                "extracted file exceeded 256 MiB cap".to_owned(),
            ));
        }
        out.write_all(&buf[..n])?;
    }
    out.sync_all()?;
    Ok(())
}

fn visit_tar_gz(
    archive_path: &Path,
    binary_name: &str,
    cancel: &AtomicBool,
    mut on_entry: impl FnMut(&str, u64, &mut dyn io::Read) -> Result<bool, UpdateError>,
) -> Result<(), UpdateError> {
    let mut decoder = GzDecoder::new(File::open(archive_path)?);
    let mut header = [0u8; 512];
    let mut long_name: Option<String> = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        if !read_exact_or_eof(&mut decoder, &mut header)? || header.iter().all(|&b| b == 0) {
            return Ok(());
        }
        let typeflag = header[156];
        let size = parse_tar_size(&header[124..136])?;
        let name = long_name.take().unwrap_or_else(|| parse_tar_name(&header));
        if typeflag == b'L' && size <= 64 * 1024 {
            let mut buf = vec![0u8; size as usize];
            decoder.read_exact(&mut buf)?;
            skip_tar_padding(&mut decoder, size)?;
            long_name = Some(
                String::from_utf8_lossy(&buf)
                    .trim_end_matches('\0')
                    .to_owned(),
            );
            continue;
        }
        if matches!(typeflag, 0 | b'0')
            && let Some(file_name) = is_safe_staged_filename(&name, binary_name)
        {
            if size > MAX_UPDATE_BYTES {
                return Err(UpdateError::InvalidArchive(
                    "tar entry exceeded 256 MiB cap".into(),
                ));
            }
            let mut limited = (&mut decoder).take(size);
            let done = on_entry(&file_name, size, &mut limited)?;
            if done {
                return Ok(());
            }
            skip_tar_padding(&mut decoder, size)?;
            continue;
        }
        discard_exact(&mut decoder, size, cancel)?;
        skip_tar_padding(&mut decoder, size)?;
    }
}

fn extract_tar_gz(
    archive_path: &Path,
    dest_dir: &Path,
    binary_name: &str,
    cancel: &AtomicBool,
) -> Result<(), UpdateError> {
    let mut extracted_main = false;
    visit_tar_gz(archive_path, binary_name, cancel, |file_name, _, reader| {
        copy_bounded(reader, &dest_dir.join(file_name), cancel)?;
        if file_name == binary_name {
            extracted_main = true;
        }
        Ok(false)
    })?;
    if !extracted_main {
        return Err(UpdateError::InvalidArchive(format!(
            "binary '{binary_name}' not found in tar.gz"
        )));
    }
    Ok(())
}

pub fn sha256_of_binary_in_archive(
    archive_path: &Path,
    binary_name: &str,
    is_zip: bool,
    cancel: &AtomicBool,
) -> Result<Option<String>, UpdateError> {
    if is_zip {
        hash_zip_entry(archive_path, binary_name, cancel)
    } else {
        hash_tar_gz_entry(archive_path, binary_name, cancel)
    }
}

fn hash_bounded(mut reader: impl io::Read, cancel: &AtomicBool) -> Result<String, UpdateError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; COPY_BUF_BYTES];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_UPDATE_BYTES {
            return Err(UpdateError::InvalidArchive(
                "entry exceeded 256 MiB cap".into(),
            ));
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hash_tar_gz_entry(
    archive_path: &Path,
    binary_name: &str,
    cancel: &AtomicBool,
) -> Result<Option<String>, UpdateError> {
    let mut found = None;
    visit_tar_gz(
        archive_path,
        binary_name,
        cancel,
        |file_name, size, reader| {
            if file_name == binary_name {
                found = Some(hash_bounded(reader, cancel)?);
                Ok(true)
            } else {
                discard_exact(reader, size, cancel)?;
                Ok(false)
            }
        },
    )?;
    Ok(found)
}

fn hash_zip_entry(
    archive_path: &Path,
    binary_name: &str,
    cancel: &AtomicBool,
) -> Result<Option<String>, UpdateError> {
    let mut file = File::open(archive_path)?;
    for (name, method, comp_size, local_offset) in scan_zip_targets(&mut file, binary_name, cancel)?
    {
        if name != binary_name {
            continue;
        }
        seek_zip_entry_data(&mut file, local_offset)?;
        let limited = (&mut file).take(comp_size);
        let digest = match method {
            0 => hash_bounded(limited, cancel)?,
            8 => hash_bounded(DeflateDecoder::new(limited), cancel)?,
            other => {
                return Err(UpdateError::InvalidArchive(format!(
                    "unsupported zip method {other}"
                )));
            }
        };
        return Ok(Some(digest));
    }
    Ok(None)
}

fn scan_zip_targets(
    file: &mut File,
    binary_name: &str,
    cancel: &AtomicBool,
) -> Result<Vec<(String, u16, u64, u64)>, UpdateError> {
    let len = file.metadata()?.len();
    let tail_len = len.min(66 * 1024) as usize;
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;
    let eocd_pos = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(|| UpdateError::InvalidArchive("missing zip EOCD record".into()))?;
    if eocd_pos + 22 > tail.len() {
        return Err(UpdateError::InvalidArchive("truncated zip EOCD".into()));
    }
    let eocd = &tail[eocd_pos..];
    let entry_count = u16::from_le_bytes([eocd[10], eocd[11]]) as usize;
    let cd_offset = u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]) as u64;
    let mut targets = Vec::new();
    file.seek(SeekFrom::Start(cd_offset))?;
    for _ in 0..entry_count {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        let mut cd = [0u8; 46];
        file.read_exact(&mut cd)?;
        if &cd[0..4] != b"PK\x01\x02" {
            return Err(UpdateError::InvalidArchive(
                "invalid zip central dir".into(),
            ));
        }
        let method = u16::from_le_bytes([cd[10], cd[11]]);
        let comp_size = u32::from_le_bytes([cd[20], cd[21], cd[22], cd[23]]) as u64;
        let uncomp_size = u32::from_le_bytes([cd[24], cd[25], cd[26], cd[27]]) as u64;
        let name_len = u16::from_le_bytes([cd[28], cd[29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[30], cd[31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[32], cd[33]]) as usize;
        let local_offset = u32::from_le_bytes([cd[42], cd[43], cd[44], cd[45]]) as u64;
        let mut name_buf = vec![0u8; name_len];
        file.read_exact(&mut name_buf)?;
        file.seek(SeekFrom::Current((extra_len + comment_len) as i64))?;
        let name = String::from_utf8_lossy(&name_buf);
        if let Some(file_name) = is_safe_staged_filename(&name, binary_name) {
            if uncomp_size > MAX_UPDATE_BYTES {
                return Err(UpdateError::InvalidArchive(
                    "zip entry exceeded 256 MiB cap".into(),
                ));
            }
            targets.push((file_name, method, comp_size, local_offset));
        }
    }
    Ok(targets)
}

fn seek_zip_entry_data(file: &mut File, local_offset: u64) -> Result<(), UpdateError> {
    file.seek(SeekFrom::Start(local_offset))?;
    let mut lh = [0u8; 30];
    file.read_exact(&mut lh)?;
    if &lh[0..4] != b"PK\x03\x04" {
        return Err(UpdateError::InvalidArchive(
            "invalid zip local header".into(),
        ));
    }
    let lh_name_len = u16::from_le_bytes([lh[26], lh[27]]) as i64;
    let lh_extra_len = u16::from_le_bytes([lh[28], lh[29]]) as i64;
    file.seek(SeekFrom::Current(lh_name_len + lh_extra_len))?;
    Ok(())
}

fn extract_zip(
    archive_path: &Path,
    dest_dir: &Path,
    binary_name: &str,
    cancel: &AtomicBool,
) -> Result<(), UpdateError> {
    let mut file = File::open(archive_path)?;
    let targets = scan_zip_targets(&mut file, binary_name, cancel)?;
    let mut extracted_main = false;
    for (file_name, method, comp_size, local_offset) in targets {
        seek_zip_entry_data(&mut file, local_offset)?;
        let limited = (&mut file).take(comp_size);
        let out_path = dest_dir.join(&file_name);
        match method {
            0 => copy_bounded(limited, &out_path, cancel)?,
            8 => copy_bounded(DeflateDecoder::new(limited), &out_path, cancel)?,
            other => {
                return Err(UpdateError::InvalidArchive(format!(
                    "unsupported zip method {other}"
                )));
            }
        }
        if file_name == binary_name {
            extracted_main = true;
        }
    }
    if !extracted_main {
        return Err(UpdateError::InvalidArchive(format!(
            "binary '{binary_name}' not found in zip"
        )));
    }
    Ok(())
}

fn parse_tar_name(header: &[u8; 512]) -> String {
    let cstr = |b: &[u8]| {
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..end]).into_owned()
    };
    let (name, prefix) = (cstr(&header[0..100]), cstr(&header[345..500]));
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

fn parse_tar_size(bytes: &[u8]) -> Result<u64, UpdateError> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let trimmed = String::from_utf8_lossy(&bytes[..end]).trim().to_owned();
    if trimmed.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(&trimmed, 8)
        .map_err(|_| UpdateError::InvalidArchive(format!("invalid tar size: {trimmed}")))
}

fn read_exact_or_eof(reader: &mut impl io::Read, buf: &mut [u8]) -> Result<bool, UpdateError> {
    let mut off = 0;
    while off < buf.len() {
        let n = reader.read(&mut buf[off..])?;
        if n == 0 {
            return if off == 0 {
                Ok(false)
            } else {
                Err(io::Error::from(io::ErrorKind::UnexpectedEof).into())
            };
        }
        off += n;
    }
    Ok(true)
}

fn discard_exact(
    reader: &mut (impl io::Read + ?Sized),
    mut rem: u64,
    cancel: &AtomicBool,
) -> Result<(), UpdateError> {
    let mut buf = [0u8; 16 * 1024];
    while rem > 0 {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        let want = (rem as usize).min(buf.len());
        let n = reader.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        rem -= n as u64;
    }
    Ok(())
}

fn skip_tar_padding(reader: &mut impl io::Read, size: u64) -> Result<(), UpdateError> {
    let rem = (size % 512) as usize;
    if rem == 0 {
        return Ok(());
    }
    let mut pad = [0u8; 512];
    reader.read_exact(&mut pad[..(512 - rem)])?;
    Ok(())
}
