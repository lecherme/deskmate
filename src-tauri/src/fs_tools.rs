// File tools for the agent. Same behavior as src/tools/fs.ts; every path goes
// through resolve(), so nothing outside the workspace can be read or changed.
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

// Keep in sync with MAX_LINES in src/tools/fs-specs.ts.
const MAX_LINES: usize = 400;

// Mirrors ToolError in src/core/tools.ts: a stable code plus a hint for the model.
#[derive(Debug, Serialize)]
pub struct ToolError {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<&'static str>,
}

pub type ToolResult = Result<String, ToolError>;

fn err(code: &'static str, message: impl Into<String>, hint: &'static str) -> ToolError {
    ToolError { code, message: message.into(), hint: Some(hint) }
}

impl From<std::io::Error> for ToolError {
    fn from(e: std::io::Error) -> Self {
        ToolError { code: "TOOL_FAILED", message: e.to_string(), hint: None }
    }
}

// Is there anything at this path? Doesn't follow links, so a broken link counts.
fn present(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

// Path::starts_with compares whole components, so "/ws-private" is not inside "/ws".
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf, ToolError> {
    let root = root.canonicalize()?;
    let outside = || {
        err("OUTSIDE_WORKSPACE", format!("{path} is outside the workspace"), "Use a path relative to the workspace root.")
    };

    // Collapse "." and ".." without touching the disk.
    let mut target = PathBuf::new();
    for part in root.join(path).components() {
        match part {
            Component::ParentDir => {
                target.pop();
            }
            Component::CurDir => {}
            other => target.push(other),
        }
    }
    if !target.starts_with(&root) {
        return Err(outside());
    }

    // The target may not exist yet, so check where its deepest existing ancestor really is.
    for ancestor in target.ancestors() {
        if let Ok(real) = ancestor.canonicalize() {
            return if real.starts_with(&root) { Ok(target) } else { Err(outside()) };
        }
        if present(ancestor) {
            return Err(err("OUTSIDE_WORKSPACE", format!("{path} goes through a broken link"), "Use a different path."));
        }
    }
    Err(outside())
}

pub fn exists(root: &Path, path: &str) -> Result<bool, ToolError> {
    Ok(present(&resolve(root, path)?))
}

pub fn list_dir(root: &Path, path: &str) -> ToolResult {
    let dir = resolve(root, path)?;
    let entries =
        fs::read_dir(dir).map_err(|_| err("NOT_FOUND", format!("No directory at {path}"), "Call list_dir on the parent first."))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        let mut name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type()?.is_dir() {
            name.push('/');
        }
        names.push(name);
    }
    if names.is_empty() {
        return Ok("(empty)".into());
    }
    names.sort();
    Ok(names.join("\n"))
}

pub fn read_file(root: &Path, path: &str, offset: Option<usize>) -> ToolResult {
    let file = resolve(root, path)?;
    if file.is_dir() {
        return Err(err("IS_DIRECTORY", format!("{path} is a directory"), "Use list_dir."));
    }
    if !file.exists() {
        return Err(err("NOT_FOUND", format!("No file at {path}"), "Check the name with list_dir."));
    }
    let text = String::from_utf8(fs::read(file)?)
        .map_err(|_| err("NOT_TEXT", format!("{path} is not a UTF-8 text file"), "Judge it by its name, or tell the user you can't read it."))?;
    let lines: Vec<&str> = text.split('\n').collect();
    let start = offset.unwrap_or(1).max(1);
    let body: Vec<&str> = lines.iter().skip(start - 1).take(MAX_LINES).copied().collect();
    let end = start - 1 + body.len();
    let body = body.join("\n");
    if !body.is_empty() && end < lines.len() {
        return Ok(format!("{body}\n[lines {start}-{end} of {}; call again with offset={} for more]", lines.len(), end + 1));
    }
    Ok(body)
}

pub fn write_file(root: &Path, path: &str, content: &str) -> ToolResult {
    let file = resolve(root, path)?;
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(file, content)?;
    Ok(format!("Wrote {} chars to {path}", content.chars().count()))
}

// What it takes to undo a move.
#[derive(Debug)]
pub struct Moved {
    from: String,
    to: String,
    // Folders this move had to create, deepest first.
    created: Vec<PathBuf>,
}

pub fn move_file(root: &Path, from: &str, to: &str) -> Result<Moved, ToolError> {
    let src = resolve(root, from)?;
    let dst = resolve(root, to)?;
    if src == root.canonicalize()? {
        return Err(ToolError { code: "INVALID", message: "Cannot move the workspace root".into(), hint: None });
    }
    if !present(&src) {
        return Err(err("NOT_FOUND", format!("No file at {from}"), "Check the name with list_dir."));
    }
    if present(&dst) {
        return Err(err("ALREADY_EXISTS", format!("{to} already exists"), "Pick another name, or include the file name if 'to' is a folder."));
    }
    let created: Vec<PathBuf> = dst.ancestors().skip(1).take_while(|p| !present(p)).map(Path::to_path_buf).collect();
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(src, dst)?;
    Ok(Moved { from: from.into(), to: to.into(), created })
}

// Puts files back, newest move first, and returns the paths that couldn't be restored.
pub fn undo_moves(root: &Path, moves: Vec<Moved>) -> Vec<String> {
    let mut failed = Vec::new();
    for m in moves.into_iter().rev() {
        if move_file(root, &m.to, &m.from).is_err() {
            failed.push(m.to);
        }
        for dir in m.created {
            // Only removes empty folders; anything put there since stays.
            let _ = fs::remove_dir(dir);
        }
    }
    failed
}

pub fn delete_file(root: &Path, path: &str) -> ToolResult {
    let file = resolve(root, path)?;
    let Ok(meta) = fs::symlink_metadata(&file) else {
        return Err(err("NOT_FOUND", format!("No file at {path}"), "Check the name with list_dir."));
    };
    if meta.is_dir() {
        return Err(err("IS_DIRECTORY", format!("{path} is a folder"), "Only files can be deleted."));
    }
    fs::remove_file(file)?;
    Ok(format!("Deleted {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // A workspace next to a file and a folder the agent must never reach.
    struct Fixture {
        base: PathBuf,
        ws: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!("deskmate-rs-{}-{name}", std::process::id()));
            let ws = base.join("ws");
            fs::create_dir_all(ws.join("docs")).unwrap();
            fs::create_dir_all(base.join("ws-private")).unwrap();
            fs::write(base.join("secret.txt"), "nope").unwrap();
            fs::write(ws.join("a.txt"), "A").unwrap();
            Fixture { base, ws }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    fn code<T>(r: Result<T, ToolError>) -> &'static str {
        r.err().map_or("ok", |e| e.code)
    }

    #[test]
    fn guard_refuses_paths_outside() {
        let f = Fixture::new("guard");
        let abs = f.base.join("secret.txt");
        for p in ["..", "../secret.txt", "../ws-private", "docs/../../secret.txt", abs.to_str().unwrap()] {
            assert_eq!(code(resolve(&f.ws, p)), "OUTSIDE_WORKSPACE", "{p}");
        }
        assert_eq!(code(resolve(&f.ws, "docs/../new/b.txt")), "ok");
    }

    #[cfg(unix)]
    #[test]
    fn guard_refuses_links_that_lead_outside() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new("links");
        symlink(&f.base, f.ws.join("link")).unwrap();
        symlink(f.base.join("new.txt"), f.ws.join("dangling")).unwrap();
        assert_eq!(code(read_file(&f.ws, "link/secret.txt", None)), "OUTSIDE_WORKSPACE");
        assert_eq!(code(write_file(&f.ws, "link/x.txt", "x")), "OUTSIDE_WORKSPACE");
        assert_eq!(code(write_file(&f.ws, "dangling", "x")), "OUTSIDE_WORKSPACE");
        assert!(!f.base.join("new.txt").exists());
    }

    #[test]
    fn lists_reads_and_writes() {
        let f = Fixture::new("rw");
        assert_eq!(list_dir(&f.ws, ".").unwrap(), "a.txt\ndocs/");
        assert_eq!(list_dir(&f.ws, "docs").unwrap(), "(empty)");
        assert_eq!(code(list_dir(&f.ws, "nope")), "NOT_FOUND");
        write_file(&f.ws, "docs/sub/b.md", "你好").unwrap();
        assert_eq!(read_file(&f.ws, "docs/sub/b.md", None).unwrap(), "你好");
        assert_eq!(code(read_file(&f.ws, "docs", None)), "IS_DIRECTORY");
        assert_eq!(code(read_file(&f.ws, "nope", None)), "NOT_FOUND");
        fs::write(f.ws.join("img"), [0xff, 0xfe]).unwrap();
        assert_eq!(code(read_file(&f.ws, "img", None)), "NOT_TEXT");
        assert!(exists(&f.ws, "a.txt").unwrap());
        assert!(!exists(&f.ws, "new.txt").unwrap());
    }

    #[test]
    fn pages_long_files() {
        let f = Fixture::new("pages");
        let long: Vec<String> = (1..=1000).map(|i| format!("line {i}")).collect();
        fs::write(f.ws.join("long.txt"), long.join("\n")).unwrap();
        let first = read_file(&f.ws, "long.txt", None).unwrap();
        assert!(first.contains("line 400\n[lines 1-400 of 1000; call again with offset=401"));
        assert!(read_file(&f.ws, "long.txt", Some(990)).unwrap().ends_with("line 1000"));
        assert_eq!(read_file(&f.ws, "long.txt", Some(5000)).unwrap(), "");
    }

    #[test]
    fn moves_without_overwriting_and_deletes_only_files() {
        let f = Fixture::new("move");
        fs::write(f.ws.join("b.txt"), "B").unwrap();
        assert_eq!(code(move_file(&f.ws, "a.txt", "b.txt")), "ALREADY_EXISTS");
        assert_eq!(code(move_file(&f.ws, "a.txt", "docs")), "ALREADY_EXISTS");
        assert_eq!(code(move_file(&f.ws, "a.txt", "../a.txt")), "OUTSIDE_WORKSPACE");
        assert_eq!(code(move_file(&f.ws, "nope", "c.txt")), "NOT_FOUND");
        assert_eq!(code(move_file(&f.ws, ".", "x")), "INVALID");
        move_file(&f.ws, "a.txt", "archive/2026/a.txt").unwrap();
        assert_eq!(fs::read_to_string(f.ws.join("archive/2026/a.txt")).unwrap(), "A");
        assert!(!f.ws.join("a.txt").exists());

        assert_eq!(code(delete_file(&f.ws, "docs")), "IS_DIRECTORY");
        assert_eq!(code(delete_file(&f.ws, "../secret.txt")), "OUTSIDE_WORKSPACE");
        delete_file(&f.ws, "b.txt").unwrap();
        assert_eq!(code(delete_file(&f.ws, "b.txt")), "NOT_FOUND");
    }

    #[test]
    fn undo_restores_files_and_removes_only_folders_it_created() {
        let f = Fixture::new("undo");
        fs::write(f.ws.join("b.txt"), "B").unwrap();
        let moves = vec![
            move_file(&f.ws, "a.txt", "x/y/a.txt").unwrap(),
            move_file(&f.ws, "b.txt", "x/b.txt").unwrap(),
            move_file(&f.ws, "x/b.txt", "docs/c.txt").unwrap(),
        ];
        assert!(undo_moves(&f.ws, moves).is_empty());
        assert_eq!(list_dir(&f.ws, ".").unwrap(), "a.txt\nb.txt\ndocs/");
        assert_eq!(fs::read_to_string(f.ws.join("b.txt")).unwrap(), "B");
    }

    #[test]
    fn undo_never_overwrites_and_reports_what_it_could_not_restore() {
        let f = Fixture::new("undo-fail");
        fs::write(f.ws.join("b.txt"), "B").unwrap();
        let moves = vec![move_file(&f.ws, "a.txt", "x/a.txt").unwrap(), move_file(&f.ws, "b.txt", "x/b.txt").unwrap()];
        fs::write(f.ws.join("a.txt"), "new").unwrap();
        assert_eq!(undo_moves(&f.ws, moves), ["x/a.txt"]);
        assert_eq!(fs::read_to_string(f.ws.join("a.txt")).unwrap(), "new");
        assert_eq!(fs::read_to_string(f.ws.join("x/a.txt")).unwrap(), "A");
        assert!(f.ws.join("b.txt").exists());
    }
}
