// Turns Word and Excel files into lines of text for read_file. PDFs are read in the window
// instead (ui/pdf.ts). Files may be damaged or made to do harm, so what they unpack to is limited.
use std::collections::HashMap;
use std::io::{Cursor, Read, Seek};

use calamine::{DataRef, Dimensions, Reader as _, SheetVisible, Xlsx, XlsxError};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use zip::result::ZipError;
use zip::ZipArchive;

use crate::file_kind::{EXCEL, WORD};
use crate::fs_tools::{err, ToolError};

// A small file can unpack to an enormous one.
const MAX_UNPACKED: u64 = 200_000_000;
const MAX_TEXT: usize = 50_000_000;

type Lines = Result<Vec<String>, ToolError>;

// None if `kind` is not something this can read.
pub fn lines_of(kind: &str, bytes: &[u8]) -> Option<Lines> {
    let read = match kind {
        WORD => word,
        EXCEL => excel,
        _ => return None,
    };
    // A bug in a library must not take the app down.
    Some(guarded(|| read(bytes)))
}

fn guarded(read: impl FnOnce() -> Lines + std::panic::UnwindSafe) -> Lines {
    std::panic::catch_unwind(read).unwrap_or_else(|e| {
        let why = e.downcast_ref::<String>().map(String::as_str).or(e.downcast_ref::<&str>().copied());
        Err(not_read(why.unwrap_or("the reader crashed")))
    })
}

fn damaged(why: impl std::fmt::Display) -> ToolError {
    err("DAMAGED", format!("The file is damaged or incomplete, so nothing was read: {why}"), "Tell the user, and don't guess what is in it. They can check whether it opens in Word or Excel.")
}

// For errors that don't prove anything about the file.
fn not_read(why: impl std::fmt::Display) -> ToolError {
    err("TOOL_FAILED", format!("The app failed to read the file: {why}"), "Tell the user the app failed to read it. The file itself may be fine, so don't call it damaged, and don't guess what is in it.")
}

fn zip_error(e: ZipError) -> ToolError {
    match e {
        ZipError::UnsupportedArchive(_) | ZipError::CompressionMethodNotSupported(_) => not_read(e),
        _ => damaged(e),
    }
}

// open() has found the file whole by then, so only broken XML or a missing part is its fault.
fn excel_error(e: XlsxError) -> ToolError {
    match e {
        XlsxError::Xml(_) | XlsxError::XmlAttr(_) | XlsxError::XmlEof(_) | XlsxError::FileNotFound(_) | XlsxError::RelationshipNotFound => damaged(e),
        XlsxError::Zip(e) => zip_error(e),
        _ => not_read(e),
    }
}

// Counts text as it is written out, because that can be far more than the file holds.
fn count(size: &mut usize, text: &str) -> Result<(), ToolError> {
    *size += text.len();
    if *size > MAX_TEXT { Err(too_large()) } else { Ok(()) }
}

fn too_large() -> ToolError {
    err("TOO_LARGE", "The file holds too much to read", "Tell the user it is too large to read.")
}

// Unpacks everything once, without keeping it, to learn whether it is whole and not too large.
fn open(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, ToolError> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let mut left = MAX_UNPACKED;
    for i in 0..zip.len() {
        left -= std::io::copy(&mut zip.by_index(i).map_err(zip_error)?.take(left), &mut std::io::sink()).map_err(|e| {
            if e.kind() == std::io::ErrorKind::Unsupported { not_read(e) } else { damaged(e) }
        })?;
        if left == 0 {
            return Err(too_large());
        }
    }
    Ok(zip)
}

fn part<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<String, ToolError> {
    let mut text = String::new();
    zip.by_name(name).map_err(zip_error)?.take(MAX_UNPACKED).read_to_string(&mut text).map_err(damaged)?;
    Ok(text)
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    let a = e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name)?;
    Some(a.value.to_string())
}

// Which styles are headings, and of what level. Templates often have their own styles that are
// based on the built-in ones.
fn headings(styles: &str) -> Result<HashMap<String, usize>, ToolError> {
    let mut found: HashMap<String, (Option<usize>, Option<String>)> = HashMap::new();
    let mut id = String::new();
    let mut xml = Reader::from_str(styles);
    loop {
        match xml.read_event().map_err(damaged)? {
            Event::Start(e) | Event::Empty(e) => {
                let value = attr(&e, "val").unwrap_or_default();
                let style = found.entry(id.clone()).or_default();
                match e.local_name().as_ref() {
                    "style" => id = attr(&e, "styleId").unwrap_or_default(),
                    "name" if value.eq_ignore_ascii_case("title") => style.0 = Some(1),
                    "name" => {
                        if let Some(n) = value.to_lowercase().strip_prefix("heading ").and_then(|n| n.parse().ok()).filter(|n| (1..=9).contains(n)) {
                            style.0 = Some(n);
                        }
                    }
                    "outlineLvl" => style.0 = style.0.or(level(&value)),
                    "basedOn" => style.1 = Some(value),
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let level_of = |id: &String| {
        let mut style = found.get(id)?;
        // Limited, because styles might be based on each other in a circle.
        for _ in 0..10 {
            if style.0.is_some() {
                break;
            }
            style = found.get(style.1.as_ref()?)?;
        }
        style.0
    };
    Ok(found.keys().filter_map(|id| Some((id.clone(), level_of(id)?))).collect())
}

// Word counts from 0; 9 means body text.
fn level(outline: &str) -> Option<usize> {
    outline.parse::<usize>().ok().filter(|n| *n < 9).map(|n| n + 1)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Default)]
struct Paragraph {
    text: String,
    heading: Option<usize>,
    list: bool,
}

#[derive(Default)]
struct Row {
    cells: Vec<String>,
    cell: String,
    // What merging does to this cell.
    note: String,
}

fn word(bytes: &[u8]) -> Lines {
    let mut zip = open(bytes)?;
    let names: Vec<String> = zip.file_names().flatten().map(|n| n.into_owned()).collect();
    let has = |start: &str| names.iter().any(|n| n.starts_with(start));
    let styles = if has("word/styles.xml") { headings(&part(&mut zip, "word/styles.xml")?)? } else { HashMap::new() };
    let body = part(&mut zip, "word/document.xml")?;

    let (mut out, mut size) = (Vec::new(), 0);
    // Stacks: a paragraph can hold a text box with its own paragraphs, a cell can hold a table.
    let mut paragraphs: Vec<Paragraph> = Vec::new();
    let mut rows: Vec<Row> = Vec::new();
    let (mut in_text, mut skipping, mut deleted, mut whole) = (false, 0, false, false);
    let mut xml = Reader::from_str(&body);
    // <a/> arrives as <a></a>, so nothing below has to handle both.
    xml.config_mut().expand_empty_elements = true;
    loop {
        let event = xml.read_event().map_err(damaged)?;
        // Text that was deleted or moved away while tracking changes, and second copies of text boxes.
        let skip = |name: &str| matches!(name, "del" | "moveFrom" | "Fallback");
        match &event {
            Event::Start(e) if skip(e.local_name().as_ref()) => {
                skipping += 1;
                deleted |= e.local_name().as_ref() != "Fallback";
            }
            Event::End(e) if skip(e.local_name().as_ref()) => skipping -= 1,
            Event::Eof => break,
            _ => {}
        }
        if skipping > 0 {
            continue;
        }
        match event {
            Event::Start(e) => {
                let value = attr(&e, "val");
                let p = paragraphs.last_mut();
                match (e.local_name().as_ref(), p) {
                    ("p", _) => paragraphs.push(Paragraph::default()),
                    ("tr", _) => rows.push(Row::default()),
                    ("t", _) => in_text = true,
                    ("pStyle", Some(p)) => p.heading = p.heading.or(styles.get(&value.unwrap_or_default()).copied()),
                    ("outlineLvl", Some(p)) => p.heading = level(&value.unwrap_or_default()),
                    ("numPr", Some(p)) => p.list = true,
                    ("tab" | "br" | "cr", Some(p)) => p.text.push(' '),
                    ("noBreakHyphen", Some(p)) => p.text.push('-'),
                    ("pic" | "imagedata", Some(p)) => p.text.push_str("[picture]"),
                    ("gridSpan", _) => {
                        if let (Some(row), Some(n)) = (rows.last_mut(), value.filter(|n| n != "1")) {
                            let note = format!(" (spans {n} columns)");
                            count(&mut size, &note)?;
                            row.note.push_str(&note);
                        }
                    }
                    ("vMerge", _) if value.as_deref() != Some("restart") => {
                        if let Some(row) = rows.last_mut() {
                            let note = "(merged with the cell above)";
                            count(&mut size, note)?;
                            row.note.push_str(note);
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) if in_text => {
                if let Some(p) = paragraphs.last_mut() {
                    p.text.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) if in_text => {
                let char = r.resolve_char_ref().map_err(damaged)?;
                let named = quick_xml::escape::resolve_xml_entity(&r).map(String::from);
                if let (Some(p), Some(text)) = (paragraphs.last_mut(), char.map(String::from).or(named)) {
                    p.text.push_str(&text);
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "t" => in_text = false,
                "p" => {
                    let p = paragraphs.pop().unwrap_or_default();
                    count(&mut size, &p.text)?;
                    let text = one_line(&p.text);
                    if text.is_empty() {
                        continue;
                    }
                    if let Some(row) = rows.last_mut() {
                        row.cell.push_str(&format!(" {text}"));
                    } else if let Some(n) = p.heading {
                        out.push(format!("{} {text}", "#".repeat(n)));
                    } else {
                        out.push(if p.list { format!("- {text}") } else { text });
                    }
                }
                "tc" => {
                    if let Some(row) = rows.last_mut() {
                        let cell = std::mem::take(&mut row.cell) + &std::mem::take(&mut row.note);
                        row.cells.push(cell.trim().replace('|', "\\|"));
                    }
                }
                "tr" => {
                    let line = format!("| {} |", rows.pop().unwrap_or_default().cells.join(" | "));
                    match rows.last_mut() {
                        Some(outer) => {
                            count(&mut size, &line)?;
                            outer.cell.push_str(&format!(" {line}"));
                        }
                        None => out.push(line),
                    }
                }
                "document" => whole = true,
                _ => {}
            },
            _ => {}
        }
    }
    if !whole {
        return Err(damaged("the text breaks off"));
    }
    if out.is_empty() {
        return Err(err("NO_TEXT", "The document has no text", "Tell the user. It may be empty or hold only pictures."));
    }
    let extras = [("word/header", "headers"), ("word/footer", "footers"), ("word/footnotes", "footnotes"), ("word/endnotes", "endnotes"), ("word/comments", "comments")];
    let mut left_out: Vec<&str> = extras.iter().filter(|(file, _)| has(file)).map(|(_, name)| *name).collect();
    if deleted {
        left_out.push("text deleted in tracked changes");
    }
    if !left_out.is_empty() {
        out.insert(0, format!("[left out: {}]", left_out.join(", ")));
    }
    Ok(out)
}

const SHEET: &str = "[sheet ";

fn excel(bytes: &[u8]) -> Lines {
    open(bytes)?;
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(excel_error)?;
    let sheets = book.sheets_metadata().to_vec();
    let (mut out, mut size) = (Vec::new(), 0);
    for (i, sheet) in sheets.iter().enumerate() {
        let hidden = if sheet.visible == SheetVisible::Visible { "" } else { ", hidden" };
        out.push(format!("{SHEET}{} of {}: {}{hidden}]", i + 1, sheets.len(), one_line(&sheet.name)));
        if sheet.typ != calamine::SheetType::WorkSheet {
            out.push("(not a table; it may be a chart)".into());
            continue;
        }
        let merged: HashMap<_, _> = book.merge_cells_by_sheet_name(&sheet.name).map_err(excel_error)?.into_iter().map(|d| (d.start, d)).collect();
        let mut cells = book.worksheet_cells_reader(&sheet.name).map_err(excel_error)?;
        let mut last = None;
        while let Some(c) = cells.next_cell_with_formula().map_err(excel_error)? {
            // Every formula is shown with its cell. Without that, models took a missing result, or
            // the formula next to it, for that of the cell before.
            let value = match (value(&c.value), c.formula.map(|f| short(&f))) {
                (Some(v), None) => v,
                (Some(v), Some(f)) => format!("{v} (result of ={f})"),
                // The program that wrote the file didn't calculate it.
                (None, Some(f)) => format!("(result of ={f} is not saved in the file)"),
                (None, None) => continue,
            };
            let text = format!("{}{}: {value}", name(c.pos), merged.get(&c.pos).map_or(String::new(), |d| format!(" (merged {})", area(d))));
            count(&mut size, &text)?;
            match out.last_mut() {
                Some(line) if last == Some(c.pos.0) => line.push_str(&format!(" | {text}")),
                _ => out.push(text),
            }
            last = Some(c.pos.0);
        }
        if last.is_none() {
            out.push("(empty)".into());
        }
    }
    Ok(out)
}

fn name((row, col): (u32, u32)) -> String {
    let (mut letters, mut n) = (String::new(), col + 1);
    while n > 0 {
        letters.insert(0, (b'A' + ((n - 1) % 26) as u8) as char);
        n = (n - 1) / 26;
    }
    format!("{letters}{}", row + 1)
}

fn area(d: &Dimensions) -> String {
    format!("{}:{}", name(d.start), name(d.end))
}

fn value(v: &DataRef) -> Option<String> {
    Some(match v {
        DataRef::Empty => return None,
        // Excel shows at most 15 digits; without rounding, 0.1 + 0.2 ends in ...04.
        DataRef::Float(f) => format!("{f:.14e}").parse::<f64>().unwrap_or(*f).to_string(),
        DataRef::String(s) => cell_text(s),
        DataRef::SharedString(s) => cell_text(s),
        DataRef::DateTime(d) if d.is_duration() || d.as_f64() < 1.0 => {
            let s = (d.as_f64() * 86400.0).round() as i64;
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        }
        DataRef::DateTime(d) => {
            let (year, month, day, h, m, s, _) = d.to_ymd_hms_milli();
            let time = if (h, m, s) == (0, 0, 0) { String::new() } else { format!(" {h:02}:{m:02}:{s:02}") };
            format!("{year}-{month:02}-{day:02}{time}")
        }
        DataRef::Int(n) => n.to_string(),
        DataRef::Bool(b) => b.to_string().to_uppercase(),
        DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => s.clone(),
        DataRef::Error(e) => e.to_string(),
    })
}

fn short(formula: &str) -> String {
    match formula.char_indices().nth(60) {
        Some((cut, _)) => cell_text(&formula[..cut]) + "...",
        None => cell_text(formula),
    }
}

fn cell_text(s: &str) -> String {
    one_line(s).replace('|', "\\|")
}

// The sheet that line `at` belongs to, for reading on from the middle of one.
pub fn sheet_at(lines: &[String], at: usize) -> Option<&str> {
    lines[..=at].iter().rev().find(|l| l.starts_with(SHEET)).map(|l| l.trim_matches(['[', ']']))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_kind::kind_of;

    fn read(name: &str) -> Lines {
        let bytes = std::fs::read(format!("{}/../test/docs/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        lines_of(kind_of(&bytes).unwrap(), &bytes).unwrap()
    }

    fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_word_headings_paragraphs_and_tables() {
        assert_eq!(
            read("contract.docx").unwrap(),
            [
                "[left out: headers, text deleted in tracked changes]",
                "# 租房合同",
                "# 一、租金",
                "每月租金 3,500 元，押一付三。A & B < C",
                "物业费 3200",
                "## 付款明细",
                "| 季度 | 金额 | 备注 |",
                "| 第一季 | 10500 | 含押金 |",
                "| 第二季 | 10500 | (merged with the cell above) |",
                "| 合计 | 21000 (spans 2 columns) |",
                "- 带上身份证",
                "[picture]",
                "文本框里的字",
            ]
        );
    }

    #[test]
    fn reads_every_sheet_with_the_results_of_formulas() {
        assert_eq!(
            read("sales.xlsx").unwrap(),
            [
                "[sheet 1 of 3: 明细]",
                "A1 (merged A1:C1): 一季度收入",
                "A2: 地区 | B2: 月份 | C2: 金额 | D2: 日期 | E2: 占比",
                "A3 (merged A3:A4): 华东 | B3: 一月 | C3: 40000 | D3: 2026-01-31 | E3: 0.3",
                "B4: 二月 | C4: 35500.5 | D4: 2026-02-28 09:30:00 | E4: 0.25",
                r#"C5: 75500.5 (result of =SUM(C3:C4)) | D5: (result of =C5*2 is not saved in the file) | E5: 达标 (result of =IF(C5>0,"达标","未达标"))"#,
                "B7: 两行 文字 | C7: 00123",
                "XFD9: 很远的格子",
                "[sheet 2 of 3: 空表]",
                "(empty)",
                "[sheet 3 of 3: 备注, hidden]",
                "A1: 联系人 | B1: 测试员",
            ]
        );
    }

    #[test]
    fn says_so_when_a_file_is_broken_or_empty() {
        let code = |files: &[(&str, &str)], kind| lines_of(kind, &zipped(files)).unwrap().unwrap_err().code;
        assert_eq!(code(&[("word/document.xml", "<w:document><w:body><w:p><w:r><w:t>前半")], WORD), "DAMAGED");
        assert_eq!(code(&[("word/document.xml", "<w:document><w:body></w:body></w:document>")], WORD), "NO_TEXT");
        assert_eq!(code(&[("xl/workbook.xml", "<nonsense")], EXCEL), "DAMAGED");

        // One changed byte inside a real file: never a wrong text, only the right one or an error.
        let whole = std::fs::read(format!("{}/../test/docs/sales.xlsx", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let right = read("sales.xlsx").unwrap();
        for at in (0..whole.len()).step_by(37) {
            let mut bad = whole.clone();
            bad[at] ^= 0x55;
            if let Ok(lines) = lines_of(EXCEL, &bad).unwrap() {
                assert_eq!(lines, right, "byte {at}");
            }
        }
    }

    #[test]
    fn does_not_blame_the_file_when_the_program_fails() {
        let e = guarded(|| panic!("a bug")).unwrap_err();
        assert_eq!((e.code, e.message.contains("a bug")), ("TOOL_FAILED", true), "{}", e.message);
        // A whole file, packed in a way this program doesn't know.
        let mut odd = zipped(&[("word/document.xml", "<w:document/>")]);
        let central = odd.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        for at in [8, central + 10] {
            odd[at] = 97;
        }
        let e = lines_of(WORD, &odd).unwrap().unwrap_err();
        assert_eq!(e.code, "TOOL_FAILED", "{}", e.message);
    }

    #[test]
    fn refuses_files_that_unpack_to_far_too_much() {
        let huge = " ".repeat(MAX_UNPACKED as usize + 1);
        let bomb = zipped(&[("word/document.xml", &huge)]);
        assert!(bomb.len() < 1_000_000);
        assert_eq!(lines_of(WORD, &bomb).unwrap().unwrap_err().code, "TOO_LARGE");
    }

    #[test]
    fn takes_only_real_heading_levels() {
        for (n, line) in [("0", "字"), ("1", "# 字"), ("9", "######### 字"), ("10", "字"), ("100000", "字"), ("18446744073709551615", "字")] {
            let styles = format!(r#"<w:styles><w:style w:styleId="a"><w:name w:val="heading {n}"/></w:style></w:styles>"#);
            let body = r#"<w:document><w:p><w:pPr><w:pStyle w:val="a"/></w:pPr><w:r><w:t>字</w:t></w:r></w:p></w:document>"#;
            let lines = lines_of(WORD, &zipped(&[("word/styles.xml", &styles), ("word/document.xml", body)])).unwrap();
            assert_eq!(lines.map_err(|e| e.message).unwrap(), [line], "heading {n}");
        }
    }

    #[test]
    fn says_too_large_when_a_word_file_holds_too_much_text() {
        let long = format!("<w:p><w:t>{}</w:t></w:p>", "a".repeat(MAX_TEXT + 1));
        let many = format!("<w:p><w:t>{}</w:t></w:p>", "a".repeat(MAX_TEXT / 50)).repeat(51);
        let in_cells = format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", format!("<w:tc>{}</w:tc>", &many[..many.len() / 51]).repeat(51));
        // Short in the file, long once written out.
        let notes = format!("<w:tr><w:tc>{}</w:tc></w:tr>", "<w:vMerge/>".repeat(MAX_TEXT / 28 + 1));
        // Every level around a table copies it and marks its bars again.
        let nested = "<w:tr><w:tc></w:tc><w:tc>".repeat(600) + &"</w:tc></w:tr>".repeat(600);
        for (name, body) in [("long", long), ("many", many), ("in cells", in_cells), ("notes", notes), ("nested", nested)] {
            let file = zipped(&[("word/document.xml", &format!("<w:document>{body}</w:document>"))]);
            let code = lines_of(WORD, &file).unwrap().map_or_else(|e| e.code, |_| "was read");
            assert_eq!(code, "TOO_LARGE", "{name}");
        }
    }
}
