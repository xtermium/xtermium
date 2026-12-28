//! A text file of this computer, for a Local file tab (ui/lib/TextFile.svelte): read whole, kept
//! in the page as text with `\n` line ends, and written back in the encoding and with the line
//! ends it had.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Files larger than this aren't opened: the editor is a plain text field, and the whole file
/// crosses into the page and back on every save.
/// ponytail: one limit for every computer; a paged view would lift it.
pub const MAX: u64 = 5 << 20;

/// The most of a file that isn't text that is read for its strings (`strings`).
pub const STRINGS_MAX: u64 = 64 << 20;

/// What `decode` says of a file that isn't text. The editor knows it by these words ("this file
/// isn't", TextFile.svelte `load`) and offers the file's strings instead.
const NOT_TEXT: &str = "this file isn't text xtermium can edit";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Eol {
    Lf,
    Crlf,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Encoding {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "utf-8-bom")]
    Utf8Bom,
    #[serde(rename = "utf-16le")]
    Utf16Le,
    #[serde(rename = "utf-16be")]
    Utf16Be,
}

#[derive(Serialize, Debug)]
pub struct Opened {
    /// The text, its line ends as `\n`.
    pub text: String,
    pub eol: Eol,
    pub encoding: Encoding,
    /// When the file last changed (`stamp`), to tell a change made elsewhere.
    pub stamp: u64,
}

/// When `path` last changed, in milliseconds since 1970; None when it isn't there.
pub fn stamp(path: &str) -> Option<u64> {
    let m = std::fs::metadata(path).ok()?.modified().ok()?;
    // Never 0, which the editor reads as "no file": a file dated 1970 or before is 1.
    Some(m.duration_since(UNIX_EPOCH).map_or(1, |d| (d.as_millis() as u64).max(1)))
}

/// The bytes of a file as text: UTF-8, with or without its mark, or UTF-16 with its mark.
/// ponytail: no legacy code pages (Windows-1252, Shift JIS); `encoding_rs` would add them.
pub(crate) fn decode(bytes: &[u8]) -> Result<(String, Encoding), String> {
    let wide = |b: &[u8], le: bool| {
        let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) }).collect();
        String::from_utf16(&units).map_err(|_| NOT_TEXT.to_string())
    };
    let (text, encoding) = match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => (String::from_utf8(rest.to_vec()).map_err(|_| NOT_TEXT.to_string())?, Encoding::Utf8Bom),
        [0xFF, 0xFE, rest @ ..] if rest.len() % 2 == 0 => (wide(rest, true)?, Encoding::Utf16Le),
        [0xFE, 0xFF, rest @ ..] if rest.len() % 2 == 0 => (wide(rest, false)?, Encoding::Utf16Be),
        _ => (String::from_utf8(bytes.to_vec()).map_err(|_| "this file isn't UTF-8 or UTF-16 text, so xtermium can't edit it".to_string())?, Encoding::Utf8),
    };
    // A program's file, not something to type in.
    if text.contains('\0') {
        return Err(NOT_TEXT.into());
    }
    Ok((text, encoding))
}

pub(crate) fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF], text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        Encoding::Utf16Be => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
    }
}

/// The text with `\n` line ends, and the line end the file uses: CRLF when most of its lines end
/// so (a file with both is saved with the one it has more of).
fn unix(text: &str) -> (String, Eol) {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    // A file of one line with no line end takes this system's.
    let eol = if crlf > lf || (crlf + lf == 0 && cfg!(windows)) { Eol::Crlf } else { Eol::Lf };
    (text.replace("\r\n", "\n"), eol)
}

/// The text in a file that isn't text, as `strings` prints it: every run of four or more
/// printable ASCII characters, one a line, in the order they are in the file. A run written wide
/// (UTF-16 LE, as Windows programs keep their texts) counts too. No more than `MAX` of text comes
/// back; the last line then says the rest was left out.
pub fn strings(bytes: &[u8]) -> String {
    const SHORTEST: usize = 4;
    let printable = |b: u8| b == b'\t' || (0x20..0x7f).contains(&b);
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        let wide = bytes[i..].as_chunks::<2>().0.iter().take_while(|c| printable(c[0]) && c[1] == 0).count();
        let narrow = bytes[i..].iter().take_while(|&&b| printable(b)).count();
        if wide >= SHORTEST {
            out.extend(bytes[i..i + 2 * wide].iter().step_by(2).map(|&b| b as char));
            i += 2 * wide;
        } else if narrow >= SHORTEST {
            out.extend(bytes[i..i + narrow].iter().map(|&b| b as char));
            i += narrow;
        } else {
            i += narrow.max(1);
            continue;
        }
        out.push('\n');
        if out.len() as u64 > MAX {
            out.push_str("(more strings follow: the file has too many to show)\n");
            break;
        }
    }
    out
}

/// `strings` of a file of this computer, up to `STRINGS_MAX` long.
pub fn strings_of(path: &str) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("this isn't a file that can be read".into());
    }
    if meta.len() > STRINGS_MAX {
        return Err(format!("this file is {} MB: too large to look for strings in (the limit is {} MB)", meta.len() >> 20, STRINGS_MAX >> 20));
    }
    Ok(strings(&std::fs::read(path).map_err(|e| e.to_string())?))
}

pub fn open(path: &str) -> Result<Opened, String> {
    let p = Path::new(path);
    let meta = std::fs::metadata(p).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "not found".to_string() } else { e.to_string() })?;
    if meta.is_dir() {
        return Err("this is a folder, not a file".into());
    }
    // A pipe would never answer and a device never end.
    if !meta.is_file() {
        return Err("this isn't a file that can be edited".into());
    }
    let large = |len: u64| format!("this file is {} MB: too large to edit here (the limit is {} MB)", len >> 20, MAX >> 20);
    if meta.len() > MAX {
        return Err(large(meta.len()));
    }
    // Read to the limit whatever length it claims: some files (Linux's /proc) say 0.
    let mut bytes = vec![];
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(p).map_err(|e| e.to_string())?, MAX + 1), &mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX {
        return Err(large(bytes.len() as u64));
    }
    read(&bytes, stamp(path).unwrap_or(1))
}

/// A file's bytes as the editor takes them, wherever they came from (a server's file: `files::Browser::bytes`).
pub fn read(bytes: &[u8], stamp: u64) -> Result<Opened, String> {
    let (text, encoding) = decode(bytes)?;
    let (text, eol) = unix(&text);
    Ok(Opened { text, eol, encoding, stamp })
}

/// The editor's text (line ends `\n`) as the bytes of a file with `eol` and `encoding`.
pub fn bytes(text: &str, eol: Eol, encoding: Encoding) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    encode(&if eol == Eol::Crlf { text.replace('\n', "\r\n") } else { text }, encoding)
}

/// Writes `text` (line ends `\n`) to `path` with `eol` and `encoding`; gives the file's new stamp.
/// ponytail: written in place, not to a temporary file moved over it: a crash mid-write leaves
/// half a file, but its owner, mode and links stay as they were.
pub fn save(path: &str, text: &str, eol: Eol, encoding: Encoding) -> Result<u64, String> {
    if text.len() as u64 > MAX * 2 {
        return Err("too large to save from here".into());
    }
    std::fs::write(path, bytes(text, eol, encoding)).map_err(|e| e.to_string())?;
    Ok(stamp(path).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file comes back byte for byte when nothing was typed: its encoding, its mark and its
    /// line ends are kept.
    #[test]
    fn round_trips() {
        let dir = crate::config::temp().expect("a scratch folder");
        for (i, (encoding, eol)) in [(Encoding::Utf8, Eol::Lf), (Encoding::Utf8Bom, Eol::Crlf), (Encoding::Utf16Le, Eol::Crlf), (Encoding::Utf16Be, Eol::Lf)].into_iter().enumerate() {
            let path = dir.join(format!("textfile-{i}.txt"));
            let path = path.to_str().unwrap();
            let end = if eol == Eol::Crlf { "\r\n" } else { "\n" };
            let bytes = encode(&format!("Port 22{end}# việt €{end}"), encoding);
            std::fs::write(path, &bytes).unwrap();
            let o = open(path).unwrap();
            assert_eq!((o.encoding, o.eol), (encoding, eol));
            assert_eq!(o.text, "Port 22\n# việt €\n");
            save(path, &o.text, o.eol, o.encoding).unwrap();
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
    }

    #[test]
    fn refuses_what_is_not_text() {
        assert!(decode(&[0x50, 0x4B, 0x03, 0x04, 0x00, 0x00]).is_err(), "a NUL byte");
        assert!(decode(&[0xC3, 0x28]).is_err(), "not UTF-8");
        assert_eq!(open("no/such/file-here").unwrap_err(), "not found");
    }

    /// Runs of four or more, narrow and wide, in the file's order; what is shorter, or isn't
    /// printable, is left out.
    #[test]
    fn strings_of_a_program() {
        let wide: Vec<u8> = "Wide text".bytes().flat_map(|b| [b, 0]).collect();
        let bytes = [&b"\x7fELF\x02\x01abc\0/lib64/ld-linux.so.2\0\xff\xfe"[..], &wide, b"\0\0GNU\0tab\there\n"].concat();
        assert_eq!(strings(&bytes), "/lib64/ld-linux.so.2\nWide text\ntab\there\n");
        assert_eq!(strings(b""), "");
        assert!(decode(&bytes).unwrap_err().starts_with("this file isn't"), "what the editor knows a program's file by");
        let many = strings(&b"abcd\0".repeat(2 << 20));
        assert!(many.len() as u64 <= MAX + 100 && many.ends_with("too many to show)\n"));
    }

    #[test]
    fn mixed_line_ends_take_the_majority() {
        assert_eq!(unix("a\r\nb\r\nc\n"), ("a\nb\nc\n".into(), Eol::Crlf));
        assert_eq!(unix("a\nb\nc\r\n"), ("a\nb\nc\n".into(), Eol::Lf));
    }
}
