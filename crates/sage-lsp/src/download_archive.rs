use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::{DeflateDecoder, GzDecoder};

use crate::catalog::ArchiveFormat;
use crate::error::{LspError, Result};

const MAX_EXTRACTED_BINARY_BYTES: u64 = 256 * 1024 * 1024;
const COPY_BUF_BYTES: usize = 64 * 1024;

pub(crate) fn extract_binary(
    archive_path: &Path,
    out_part_path: &Path,
    binary_name: &str,
    format: ArchiveFormat,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let res = match format {
        ArchiveFormat::Raw => copy_bounded(File::open(archive_path)?, out_part_path, cancel),
        ArchiveFormat::Gz => {
            let decoder = GzDecoder::new(File::open(archive_path)?);
            copy_bounded(decoder, out_part_path, cancel)
        }
        ArchiveFormat::TarGz => {
            extract_from_tar_gz(archive_path, out_part_path, binary_name, cancel)
        }
        ArchiveFormat::Zip => extract_from_zip(archive_path, out_part_path, binary_name, cancel),
    };
    if res.is_err() {
        let _ = fs::remove_file(out_part_path);
    }
    res
}

fn copy_bounded(mut reader: impl Read, out_path: &Path, cancel: &Arc<AtomicBool>) -> Result<()> {
    let mut out = File::create(out_path)?;
    let mut buf = [0u8; COPY_BUF_BYTES];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_EXTRACTED_BINARY_BYTES {
            return Err(LspError::DownloadFailed {
                detail: "extracted binary exceeded 256 MiB safety cap".to_owned(),
            });
        }
        out.write_all(&buf[..n])?;
    }
    out.sync_all()?;
    Ok(())
}

fn extract_from_tar_gz(
    archive_path: &Path,
    out_path: &Path,
    binary_name: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let mut decoder = GzDecoder::new(File::open(archive_path)?);
    let mut header = [0u8; 512];
    let mut long_name: Option<String> = None;

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        if !read_exact_or_eof(&mut decoder, &mut header)? {
            break;
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let typeflag = header[156];
        let size = parse_tar_size(&header[124..136])?;
        let name = long_name.take().unwrap_or_else(|| parse_tar_name(&header));

        if typeflag == b'L' && size <= 64 * 1024 {
            let mut name_buf = vec![0u8; size as usize];
            decoder.read_exact(&mut name_buf)?;
            skip_tar_padding(&mut decoder, size)?;
            let text = String::from_utf8_lossy(&name_buf);
            long_name = Some(text.trim_end_matches('\0').to_owned());
            continue;
        }

        let is_regular = matches!(typeflag, 0 | b'0');
        let matched = is_regular && entry_matches_binary(&name, binary_name);
        if matched {
            if size > MAX_EXTRACTED_BINARY_BYTES {
                return Err(LspError::DownloadFailed {
                    detail: "tar entry exceeded 256 MiB safety cap".to_owned(),
                });
            }
            let limited = (&mut decoder).take(size);
            return copy_bounded(limited, out_path, cancel);
        }

        discard_exact(&mut decoder, size, cancel)?;
        skip_tar_padding(&mut decoder, size)?;
    }

    Err(LspError::DownloadFailed {
        detail: format!("binary '{binary_name}' not found in tar.gz archive"),
    })
}

fn extract_from_zip(
    archive_path: &Path,
    out_path: &Path,
    binary_name: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let mut file = File::open(archive_path)?;
    let len = file.metadata()?.len();
    let tail_len = len.min(66 * 1024) as usize;
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;

    let eocd_pos = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(|| LspError::DownloadFailed {
            detail: "zip end-of-central-directory record not found".to_owned(),
        })?;
    if eocd_pos + 22 > tail.len() {
        return Err(LspError::DownloadFailed {
            detail: "truncated zip EOCD record".to_owned(),
        });
    }
    let eocd = &tail[eocd_pos..];
    let entry_count = u16::from_le_bytes([eocd[10], eocd[11]]) as usize;
    let cd_offset = u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]) as u64;

    file.seek(SeekFrom::Start(cd_offset))?;
    for _ in 0..entry_count {
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        let mut cd = [0u8; 46];
        file.read_exact(&mut cd)?;
        if &cd[0..4] != b"PK\x01\x02" {
            return Err(LspError::DownloadFailed {
                detail: "invalid zip central directory header".to_owned(),
            });
        }
        let method = u16::from_le_bytes([cd[10], cd[11]]);
        let comp_size = u32::from_le_bytes([cd[20], cd[21], cd[22], cd[23]]) as u64;
        let uncomp_size = u32::from_le_bytes([cd[24], cd[25], cd[26], cd[27]]) as u64;
        let name_len = u16::from_le_bytes([cd[28], cd[29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[30], cd[31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[32], cd[33]]) as usize;
        let ext_attr = u32::from_le_bytes([cd[38], cd[39], cd[40], cd[41]]);
        let local_offset = u32::from_le_bytes([cd[42], cd[43], cd[44], cd[45]]) as u64;

        let mut name_buf = vec![0u8; name_len];
        file.read_exact(&mut name_buf)?;
        file.seek(SeekFrom::Current((extra_len + comment_len) as i64))?;
        let name = String::from_utf8_lossy(&name_buf);

        let is_unix_symlink = ((ext_attr >> 16) & 0o170000) == 0o120000;
        if !is_unix_symlink && entry_matches_binary(&name, binary_name) {
            if uncomp_size > MAX_EXTRACTED_BINARY_BYTES {
                return Err(LspError::DownloadFailed {
                    detail: "zip entry exceeded 256 MiB safety cap".to_owned(),
                });
            }
            file.seek(SeekFrom::Start(local_offset))?;
            let mut lh = [0u8; 30];
            file.read_exact(&mut lh)?;
            if &lh[0..4] != b"PK\x03\x04" {
                return Err(LspError::DownloadFailed {
                    detail: "invalid zip local file header".to_owned(),
                });
            }
            let lh_name_len = u16::from_le_bytes([lh[26], lh[27]]) as i64;
            let lh_extra_len = u16::from_le_bytes([lh[28], lh[29]]) as i64;
            file.seek(SeekFrom::Current(lh_name_len + lh_extra_len))?;
            let limited = file.take(comp_size);
            return match method {
                0 => copy_bounded(limited, out_path, cancel),
                8 => copy_bounded(DeflateDecoder::new(limited), out_path, cancel),
                other => Err(LspError::DownloadFailed {
                    detail: format!("unsupported zip compression method {other}"),
                }),
            };
        }
    }

    Err(LspError::DownloadFailed {
        detail: format!("binary '{binary_name}' not found in zip archive"),
    })
}

fn entry_matches_binary(entry_name: &str, binary_name: &str) -> bool {
    if entry_name.is_empty()
        || entry_name.ends_with('/')
        || entry_name.ends_with('\\')
        || entry_name.starts_with('/')
        || entry_name.starts_with('\\')
        || entry_name.contains('\0')
        || entry_name.contains(':')
        || entry_name.split(['/', '\\']).any(|seg| seg == "..")
    {
        return false;
    }
    let trimmed = entry_name.rsplit(['/', '\\']).next().unwrap_or(entry_name);
    trimmed == binary_name || trimmed == format!("{binary_name}.exe")
}

fn parse_tar_name(header: &[u8; 512]) -> String {
    let name = cstr_slice(&header[0..100]);
    let prefix = cstr_slice(&header[345..500]);
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

fn cstr_slice(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn parse_tar_size(bytes: &[u8]) -> Result<u64> {
    let text = cstr_slice(bytes);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(trimmed, 8).map_err(|_| LspError::DownloadFailed {
        detail: format!("invalid tar entry size: {trimmed}"),
    })
}

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool> {
    let mut off = 0;
    while off < buf.len() {
        let n = reader.read(&mut buf[off..])?;
        if n == 0 {
            if off == 0 {
                return Ok(false);
            }
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        off += n;
    }
    Ok(true)
}

fn discard_exact(
    reader: &mut impl Read,
    mut remaining: u64,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let mut buf = [0u8; 16 * 1024];
    while remaining > 0 {
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::DownloadCancelled);
        }
        let want = (remaining as usize).min(buf.len());
        let n = reader.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        remaining -= n as u64;
    }
    Ok(())
}

fn skip_tar_padding(reader: &mut impl Read, size: u64) -> Result<()> {
    let rem = (size % 512) as usize;
    if rem == 0 {
        return Ok(());
    }
    let pad = 512 - rem;
    let mut buf = [0u8; 512];
    reader.read_exact(&mut buf[..pad])?;
    Ok(())
}
