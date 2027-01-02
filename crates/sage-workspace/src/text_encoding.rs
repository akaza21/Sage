use std::borrow::Cow;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::TextEncoding;

const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";
const UTF16_LE_BOM: &[u8] = b"\xff\xfe";
const BOM: char = '\u{feff}';
const BINARY_SNIFF_BYTES: usize = 8_192;
const WINDOWS_1252_FIRST: u8 = 0x80;
const WINDOWS_1252_SPECIAL: [Option<char>; 32] = [
    Some('€'),
    None,
    Some('‚'),
    Some('ƒ'),
    Some('„'),
    Some('…'),
    Some('†'),
    Some('‡'),
    Some('ˆ'),
    Some('‰'),
    Some('Š'),
    Some('‹'),
    Some('Œ'),
    None,
    Some('Ž'),
    None,
    None,
    Some('‘'),
    Some('’'),
    Some('“'),
    Some('”'),
    Some('•'),
    Some('–'),
    Some('—'),
    Some('˜'),
    Some('™'),
    Some('š'),
    Some('›'),
    Some('œ'),
    None,
    Some('ž'),
    Some('Ÿ'),
];

pub fn without_bom(text: &str) -> &str {
    text.strip_prefix(BOM).unwrap_or(text)
}

pub(crate) fn is_utf16(bytes: &[u8]) -> bool {
    bytes.starts_with(UTF16_LE_BOM)
}

pub fn decode_text(mut bytes: Vec<u8>) -> AppResult<(String, TextEncoding)> {
    if let Some(units) = bytes.strip_prefix(UTF16_LE_BOM) {
        return decode_utf16_le(units).map(|text| (text, TextEncoding::Utf16Le));
    }
    reject_binary(&bytes)?;
    let encoding = if bytes.starts_with(UTF8_BOM) {
        bytes.drain(..UTF8_BOM.len());
        TextEncoding::Utf8WithBom
    } else {
        TextEncoding::Utf8
    };
    match String::from_utf8(bytes) {
        Ok(text) => Ok((text, encoding)),
        Err(error) if encoding == TextEncoding::Utf8 => {
            decode_windows_1252(error.as_bytes()).map(|text| (text, TextEncoding::Windows1252))
        }
        Err(_) => Err(unreadable()),
    }
}

/// Decodes `bytes` from a borrowed slice without cloning the input buffer,
/// borrowing directly on UTF-8 (with or without BOM) and allocating only for
/// UTF-16LE or Windows-1252 conversion (`#1407`).
pub fn decode_text_slice(bytes: &[u8]) -> AppResult<(Cow<'_, str>, TextEncoding)> {
    if let Some(units) = bytes.strip_prefix(UTF16_LE_BOM) {
        return decode_utf16_le(units).map(|text| (Cow::Owned(text), TextEncoding::Utf16Le));
    }
    reject_binary(bytes)?;
    let (body, encoding) = if let Some(rest) = bytes.strip_prefix(UTF8_BOM) {
        (rest, TextEncoding::Utf8WithBom)
    } else {
        (bytes, TextEncoding::Utf8)
    };
    match std::str::from_utf8(body) {
        Ok(text) => Ok((Cow::Borrowed(text), encoding)),
        Err(_) if encoding == TextEncoding::Utf8 => {
            decode_windows_1252(body).map(|text| (Cow::Owned(text), TextEncoding::Windows1252))
        }
        Err(_) => Err(unreadable()),
    }
}

fn decode_utf16_le(units: &[u8]) -> AppResult<String> {
    let (pairs, rest) = units.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(unreadable());
    }
    let mut text = String::with_capacity(pairs.len());
    for decoded in char::decode_utf16(pairs.iter().map(|pair| u16::from_le_bytes(*pair))) {
        let ch = decoded.map_err(|_| unreadable())?;
        text.push(ch);
    }
    reject_binary(text.as_bytes())?;
    Ok(text)
}

fn decode_windows_1252(bytes: &[u8]) -> AppResult<String> {
    bytes
        .iter()
        .map(|byte| from_windows_1252(*byte))
        .collect::<Option<String>>()
        .ok_or_else(unreadable)
}

pub fn encode_text(text: &str, encoding: TextEncoding) -> AppResult<Cow<'_, [u8]>> {
    Ok(match encoding {
        TextEncoding::Utf8 => Cow::Borrowed(text.as_bytes()),
        TextEncoding::Utf8WithBom => Cow::Owned([UTF8_BOM, without_bom(text).as_bytes()].concat()),
        TextEncoding::Utf16Le => Cow::Owned(
            std::iter::once(BOM)
                .chain(without_bom(text).chars())
                .flat_map(|character| {
                    let mut units = [0; 2];
                    let used = character.encode_utf16(&mut units).len();
                    units.into_iter().take(used).flat_map(u16::to_le_bytes)
                })
                .collect(),
        ),
        TextEncoding::Windows1252 => Cow::Owned(to_windows_1252(text)?),
    })
}

fn to_windows_1252(text: &str) -> AppResult<Vec<u8>> {
    let name = TextEncoding::Windows1252.name();
    let bytes = text
        .chars()
        .map(|character| {
            windows_1252_byte(character).ok_or_else(|| {
                AppError::InvalidRequest(format!(
                    "\u{201c}{}\u{201d} can't be written in {name}. Choose another encoding, such as UTF-8.",
                    character.escape_debug()
                ))
            })
        })
        .collect::<AppResult<Vec<u8>>>()?;
    if !bytes.is_ascii() && std::str::from_utf8(&bytes).is_ok() {
        return Err(AppError::InvalidRequest(format!(
            "This text would be read as UTF-8 the next time, so it can't be written in {name}."
        )));
    }
    Ok(bytes)
}

fn from_windows_1252(byte: u8) -> Option<char> {
    match byte {
        b'\t' | b'\n' | b'\r' | 0x0c | 0x1b => Some(char::from(byte)),
        0..0x20 | 0x7f => None,
        0x80..0xa0 => WINDOWS_1252_SPECIAL[usize::from(byte - WINDOWS_1252_FIRST)],
        _ => Some(char::from(byte)),
    }
}

fn windows_1252_byte(character: char) -> Option<u8> {
    match u8::try_from(character) {
        Ok(byte) if from_windows_1252(byte) == Some(character) => Some(byte),
        _ => (WINDOWS_1252_FIRST..)
            .zip(WINDOWS_1252_SPECIAL)
            .find_map(|(byte, special)| (special == Some(character)).then_some(byte)),
    }
}

fn reject_binary(bytes: &[u8]) -> AppResult<()> {
    if bytes.iter().take(BINARY_SNIFF_BYTES).any(|byte| *byte == 0) {
        return Err(AppError::InvalidRequest(
            "Binary files cannot be opened in the editor.".into(),
        ));
    }
    Ok(())
}

fn unreadable() -> AppError {
    AppError::InvalidRequest(
        "This file is not valid UTF-8 or other text that Sage can read.".into(),
    )
}
