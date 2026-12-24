// Saved conversations: one JSONL file each, in the app's data folder, where the agent's
// file tools can't reach. The first line is the "meta" record; later lines are only appended.
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
pub struct ChatInfo {
    pub id: String,
    pub meta: Value,
    // Last change, in milliseconds since 1970.
    pub updated: u64,
}

// Ids become file names, so allow nothing that could lead elsewhere.
fn file(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("invalid chat id".into());
    }
    Ok(dir.join(format!("{id}.jsonl")))
}

fn info(path: &Path) -> Option<ChatInfo> {
    let mut first = String::new();
    BufReader::new(File::open(path).ok()?).read_line(&mut first).ok()?;
    let meta: Value = serde_json::from_str(&first).ok()?;
    if meta["type"] != "meta" {
        return None;
    }
    let updated = fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    Some(ChatInfo { id: path.file_stem()?.to_str()?.to_string(), meta, updated })
}

// Newest first.
pub fn list(dir: &Path) -> Vec<ChatInfo> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut chats: Vec<ChatInfo> = entries.flatten().filter_map(|e| info(&e.path())).collect();
    chats.sort_by_key(|c| std::cmp::Reverse(c.updated));
    chats
}

// Skips lines that don't parse, such as one cut off by a crash.
pub fn read(dir: &Path, id: &str) -> Result<Vec<Value>, String> {
    let text = fs::read(file(dir, id)?).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&text).lines().filter_map(|l| serde_json::from_str(l).ok()).collect())
}

pub fn append(dir: &Path, id: &str, record: &Value) -> Result<(), String> {
    let path = file(dir, id)?;
    append_line(dir, &path, record).map_err(|e| e.to_string())
}

fn append_line(dir: &Path, path: &Path, record: &Value) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut options = OpenOptions::new();
    options.create(true).read(true).append(true);
    // Chats contain what the agent read, so keep them private to this user.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut f = options.open(path)?;

    let mut line = format!("{record}\n");
    // After a crash the last line may lack its newline; don't glue the next record to it.
    if f.metadata()?.len() > 0 {
        let mut last = [0];
        f.seek(SeekFrom::End(-1))?;
        f.read_exact(&mut last)?;
        if last != *b"\n" {
            line.insert(0, '\n');
        }
    }
    f.write_all(line.as_bytes())
}

pub fn delete(dir: &Path, id: &str) -> Result<(), String> {
    fs::remove_file(file(dir, id)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saves_lists_reads_and_deletes() {
        let dir = std::env::temp_dir().join(format!("deskmate-chats-{}", std::process::id()));
        append(&dir, "a-1", &json!({"type": "meta", "title": "整理"})).unwrap();
        append(&dir, "a-1", &json!({"type": "message", "content": "多行\n内容"})).unwrap();
        fs::write(dir.join("junk.jsonl"), "not json").unwrap();

        let all = list(&dir);
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].id.as_str(), &all[0].meta["title"]), ("a-1", &json!("整理")));

        // A half-written line is skipped and doesn't damage the next one.
        OpenOptions::new().append(true).open(dir.join("a-1.jsonl")).unwrap().write_all(b"{\"type\":\"mess").unwrap();
        append(&dir, "a-1", &json!({"type": "undo"})).unwrap();
        let records = read(&dir, "a-1").unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[1]["content"], "多行\n内容");
        assert_eq!(records[2]["type"], "undo");

        for bad in ["../a-1", "", "a/b", "a.b"] {
            assert!(append(&dir, bad, &json!({})).is_err() && read(&dir, bad).is_err() && delete(&dir, bad).is_err());
        }
        delete(&dir, "a-1").unwrap();
        assert!(list(&dir).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
