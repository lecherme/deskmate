// Works out what a file really is from its contents. Names can't be trusted: people rename
// files, and an ".xls" exported by a website is often a web page.

pub const WORD: &str = "a Word document (docx)";
pub const EXCEL: &str = "an Excel workbook (xlsx)";
pub const PDF: &str = "a PDF document";
pub const LOCKED: &str = "an Office file locked with a password";
pub const BROKEN: &str = "a damaged or incomplete file (Word, Excel, PowerPoint or ZIP)";

// None means nothing here recognised it; it may still be plain text.
pub fn kind_of(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"PK\x03\x04") {
        return Some(zip_kind(&zip_names(b)));
    }
    if b.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        return Some(ole_kind(b));
    }
    let ftyp = |brands: &[&[u8; 4]]| b.get(4..8) == Some(b"ftyp") && brands.iter().any(|x| b.get(8..12) == Some(&x[..]));
    Some(match b {
        _ if b.starts_with(b"%PDF-") => PDF,
        _ if b.starts_with(b"{\\rtf") => "an RTF document",
        _ if b.starts_with(b"\x89PNG\r\n\x1a\n") => "a PNG image",
        _ if b.starts_with(b"\xFF\xD8\xFF") => "a JPEG image",
        _ if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") => "a GIF image",
        _ if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => "a WebP image",
        _ if ftyp(&[b"heic", b"heix", b"mif1", b"msf1"]) => "a HEIC image (iPhone photo)",
        _ if b.starts_with(b"Rar!\x1a\x07") => "a RAR archive",
        _ if b.starts_with(b"7z\xBC\xAF\x27\x1C") => "a 7z archive",
        _ if b.starts_with(b"\xFF\xFE") || b.starts_with(b"\xFE\xFF") => "text in UTF-16 encoding",
        _ if std::str::from_utf8(b).is_err() && is_gbk(b) => "text in an older Chinese encoding (GBK)",
        _ => return None,
    })
}

fn zip_kind(names: &[&[u8]]) -> &'static str {
    let has = |n: &str| names.contains(&n.as_bytes());
    if names.is_empty() {
        BROKEN
    } else if has("word/document.xml") {
        WORD
    } else if has("xl/workbook.xml") {
        EXCEL
    } else if has("xl/workbook.bin") {
        "an Excel workbook in the binary format (xlsb)"
    } else if has("ppt/presentation.xml") {
        "a PowerPoint presentation (pptx)"
    } else {
        "a ZIP archive"
    }
}

// File names from the zip's own index at its end. Searching the raw bytes instead would be fooled
// by a presentation with a spreadsheet embedded in it.
fn zip_names(b: &[u8]) -> Vec<&[u8]> {
    let num = |at: usize, len: usize| b.get(at..at + len).map(|s| s.iter().rev().fold(0usize, |n, x| n << 8 | *x as usize));
    let mut names = Vec::new();
    let Some(end) = b.windows(4).rposition(|w| w == b"PK\x05\x06") else { return names };
    let mut at = num(end + 16, 4).unwrap_or(b.len());
    while b.get(at..).is_some_and(|rest| rest.starts_with(b"PK\x01\x02")) {
        let (Some(name), Some(extra), Some(comment)) = (num(at + 28, 2), num(at + 30, 2), num(at + 32, 2)) else { break };
        let Some(n) = b.get(at + 46..at + 46 + name) else { break };
        names.push(n);
        at += 46 + name + extra + comment;
    }
    names
}

// The container of Office 97-2003 files, and of newer ones locked with a password.
fn ole_kind(b: &[u8]) -> &'static str {
    let has = |s: &str| {
        let wide: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
        b.windows(wide.len()).any(|w| w == wide)
    };
    if has("EncryptedPackage") {
        LOCKED
    } else if has("WordDocument") {
        "an old Word document (doc)"
    } else if has("PowerPoint Document") {
        "an old PowerPoint presentation (ppt)"
    } else if has("Workbook") || has("Book") {
        "an old Excel workbook (xls)"
    } else {
        "an old Office-style file"
    }
}

// Every byte must fit the encoding, so real binary data practically never passes.
fn is_gbk(b: &[u8]) -> bool {
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1)) {
            (0x09 | 0x0A | 0x0D | 0x20..=0x7E, _) => i += 1,
            (0x81..=0xFE, Some(0x40..=0x7E | 0x80..=0xFE)) => i += 2,
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    // The parts of a zip that zip_names reads: a leading entry, the index and its end record.
    fn zip(names: &[&str], body: &[u8]) -> Vec<u8> {
        let mut b = [b"PK\x03\x04", body].concat();
        let start = b.len() as u32;
        for n in names {
            b.extend(b"PK\x01\x02");
            b.extend([0; 24]);
            b.extend((n.len() as u16).to_le_bytes());
            b.extend([0; 16]);
            b.extend(n.as_bytes());
        }
        b.extend(b"PK\x05\x06");
        b.extend([0; 12]);
        b.extend(start.to_le_bytes());
        b.extend([0; 2]);
        b
    }

    fn ole(stream: &str) -> Vec<u8> {
        let wide = stream.encode_utf16().flat_map(u16::to_le_bytes);
        b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".iter().copied().chain([0; 100]).chain(wide).collect()
    }

    #[test]
    fn tells_office_files_apart() {
        assert_eq!(kind_of(&zip(&["[Content_Types].xml", "word/document.xml"], b"")), Some("a Word document (docx)"));
        assert_eq!(kind_of(&zip(&["xl/workbook.xml"], b"")), Some("an Excel workbook (xlsx)"));
        assert_eq!(kind_of(&zip(&["ppt/presentation.xml", "ppt/embeddings/a.xlsx"], b"xl/workbook.xml")), Some("a PowerPoint presentation (pptx)"));
        assert_eq!(kind_of(&zip(&["photos/a.jpg", "word/other.xml"], b"")), Some("a ZIP archive"));
        assert_eq!(kind_of(&ole("WordDocument")), Some("an old Word document (doc)"));
        assert_eq!(kind_of(&ole("Workbook")), Some("an old Excel workbook (xls)"));
        assert_eq!(kind_of(&ole("EncryptedPackage")), Some("an Office file locked with a password"));
    }

    #[test]
    fn recognises_text_encodings_and_leaves_the_rest_alone() {
        assert_eq!(kind_of(b"%PDF-1.7\n"), Some("a PDF document"));
        assert_eq!(kind_of(b"\xD0\xD5\xC3\xFB,1\r\n"), Some("text in an older Chinese encoding (GBK)"));
        assert_eq!(kind_of("姓名,1\n".as_bytes()), None);
        assert_eq!(kind_of(b""), None);
        assert_eq!(kind_of(&[0xff, 0x00, 0x01]), None);
    }

    #[test]
    fn survives_damaged_zips() {
        let whole = zip(&["word/document.xml"], b"");
        for cut in 0..whole.len() {
            kind_of(&whole[..cut]);
        }
        let mut bad = whole;
        let n = bad.len();
        bad[n - 6..n - 2].fill(0xff);
        assert_eq!(kind_of(&bad), Some(BROKEN));
    }

    // Checks real files without printing their names or contents:
    // KIND_FILES=<file with one path per line> cargo test real_files -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_files() {
        let mut seen = std::collections::BTreeMap::new();
        for p in std::fs::read_to_string(std::env::var("KIND_FILES").unwrap()).unwrap().lines() {
            let ext = p.rsplit('.').next().unwrap().to_lowercase();
            let Ok(b) = std::fs::read(p) else { continue };
            let kind = kind_of(&b).unwrap_or(if std::str::from_utf8(&b).is_ok() { "UTF-8 text" } else { "unknown" });
            *seen.entry((ext, kind)).or_insert(0) += 1;
        }
        for ((ext, kind), n) in seen {
            println!("{ext:6} {n:4}  {kind}");
        }
    }
}
