// File tools for the agent, matching src/tools/fs.ts. Every path goes through
// Access::resolve, so only folders the user shared can be read or changed.
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::access::{Access, Need};
use crate::file_kind::kind_of;
use crate::trash::to_trash;

// Keep in sync with src/tools/fs-specs.ts.
const MAX_LINES: usize = 400;
const MAX_CHARS: usize = 40_000;
const MAX_FILE_BYTES: u64 = 20_000_000;
const MAX_ENTRIES: usize = 500;

// Mirrors ToolError in src/core/tools.ts: a stable code plus a hint for the model.
#[derive(Debug, Serialize)]
pub struct ToolError {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<&'static str>,
}

pub type ToolResult = Result<String, ToolError>;

pub fn err(code: &'static str, message: impl Into<String>, hint: &'static str) -> ToolError {
    ToolError { code, message: message.into(), hint: Some(hint) }
}

impl From<std::io::Error> for ToolError {
    fn from(e: std::io::Error) -> Self {
        ToolError { code: "TOOL_FAILED", message: e.to_string(), hint: None }
    }
}

// Is there anything at this path? Doesn't follow links, so a broken link counts.
pub fn present(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

// Tells one file from another, and from an edited version of itself; None if nothing is there.
// Renaming keeps the id. It uses metadata only, so it is instant even for huge files.
pub fn file_id(access: &Access, path: &str) -> Result<Option<String>, ToolError> {
    let file = access.resolve(path, Need::Read)?;
    let Ok(link) = fs::symlink_metadata(&file) else { return Ok(None) };
    // For a link both count: deleting removes the link, writing replaces the file it leads to.
    Ok(Some(format!("{} {}", stamp(&link)?, stamp(&fs::metadata(&file)?)?)))
}

fn stamp(meta: &fs::Metadata) -> std::io::Result<String> {
    #[cfg(unix)]
    let number = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    // Windows: no stable way to get a file number, so the creation time stands in.
    #[cfg(not(unix))]
    let number = meta.created()?;
    Ok(format!("{number:?} {} {:?}", meta.len(), meta.modified()?))
}

// The user approved destroying one particular file. If another one is there now, or one appeared
// where there was none (`approved` is None), refuse. Nothing there means nothing to lose.
pub fn check_approved(access: &Access, path: &str, approved: Option<&str>) -> Result<(), ToolError> {
    match file_id(access, path)? {
        Some(now) if Some(now.as_str()) != approved => Err(err(
            "CHANGED",
            format!("The file at {path} is not the one the user was asked about, or it was edited since; nothing was done"),
            "Look at the folder again. If this step still makes sense, call the tool again and the user will be asked about the current file.",
        )),
        _ => Ok(()),
    }
}

pub fn list_dir(access: &Access, path: &str) -> ToolResult {
    let dir = access.resolve(path, Need::Read)?;
    let entries =
        fs::read_dir(dir).map_err(|_| err("NOT_FOUND", format!("No directory at {path}"), "Call list_dir on the parent first."))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        let mut name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if entry.file_type()?.is_dir() {
            name.push('/');
        }
        names.push(name);
    }
    if names.is_empty() {
        return Ok("(empty)".into());
    }
    names.sort();
    let total = names.len();
    if total > MAX_ENTRIES {
        names.truncate(MAX_ENTRIES);
        names.push(format!("[first {MAX_ENTRIES} of {total} entries]"));
    }
    Ok(names.join("\n"))
}

pub fn read_file(access: &Access, path: &str, offset: Option<usize>) -> ToolResult {
    let file = access.resolve(path, Need::Read)?;
    let Ok(meta) = fs::metadata(&file) else {
        return Err(err("NOT_FOUND", format!("No file at {path}"), "Check the name with list_dir."));
    };
    if meta.is_dir() {
        return Err(err("IS_DIRECTORY", format!("{path} is a directory"), "Use list_dir."));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(err("TOO_LARGE", format!("{path} is larger than 20 MB"), "Tell the user it is too large to read."));
    }
    let bytes = fs::read(file)?;
    if let Some(kind) = kind_of(&bytes) {
        return Err(err(
            "UNSUPPORTED_TYPE",
            format!("Going by its contents, {path} is {kind}. Its text can't be read yet"),
            "You can still move, rename or delete it. If the user needs what is inside, say what kind of file it is and that you can't read it yet. If the name has the wrong extension, mention that.",
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| err("NOT_TEXT", format!("{path} is not a text file, and its type is unknown"), "Judge it by its name, or tell the user you can't read it."))?;
    let lines: Vec<&str> = text.split('\n').collect();
    let start = offset.unwrap_or(1).max(1);
    let mut body: Vec<&str> = Vec::new();
    let mut size = 0;
    for &line in lines.iter().skip(start - 1).take(MAX_LINES) {
        size += line.chars().count() + 1;
        if size > MAX_CHARS && !body.is_empty() {
            break;
        }
        body.push(line);
    }
    let end = start - 1 + body.len();
    let mut out = body.join("\n");
    // Only a single very long line can still be over the limit here.
    if let Some((cut, _)) = out.char_indices().nth(MAX_CHARS) {
        out.truncate(cut);
        out.push_str(&format!("\n[line {start} cut at {MAX_CHARS} characters]"));
    }
    if !body.is_empty() && end < lines.len() {
        out.push_str(&format!("\n[lines {start}-{end} of {}; call again with offset={} for more]", lines.len(), end + 1));
    }
    Ok(out)
}

// What it takes to undo one change.
#[derive(Debug)]
pub enum Change {
    // `created`: folders the change had to create, deepest first.
    Moved { from: String, to: String, created: Vec<PathBuf> },
    // `backup` is the version it replaced, if there was one.
    Written { path: String, content: String, backup: Option<PathBuf>, created: Vec<PathBuf> },
    Deleted { path: String, backup: PathBuf },
}

// Keeps a copy in `backups`, then moves the file to the trash. The copy is for the undo
// button: macOS may not let an app read files back out of the trash.
fn discard(file: &Path, backups: &Path) -> Result<PathBuf, ToolError> {
    fs::create_dir_all(backups)?;
    let backup = (0..).map(|n| backups.join(n.to_string())).find(|p| !present(p)).unwrap();
    // A hard link is instant even for huge files, but only works on the same disk.
    if fs::hard_link(file, &backup).is_err() {
        fs::copy(file, &backup)?;
    }
    if let Err(e) = to_trash(file) {
        let _ = fs::remove_file(&backup);
        return Err(ToolError {
            code: "TRASH_FAILED",
            message: format!("Could not move it to the Trash, so nothing was changed: {e}"),
            hint: Some("Don't retry. Tell the user."),
        });
    }
    Ok(backup)
}

fn restore(backup: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(backup, to).or_else(|_| fs::copy(backup, to).and_then(|_| fs::remove_file(backup)))
}

fn missing_parents(file: &Path) -> Vec<PathBuf> {
    file.ancestors().skip(1).take_while(|p| !present(p)).map(Path::to_path_buf).collect()
}

pub fn write_file(access: &Access, backups: &Path, path: &str, content: &str) -> Result<Change, ToolError> {
    let file = access.resolve(path, Need::Write)?;
    // Writing to a link replaces the file it leads to, which resolve() has checked too.
    let file = file.canonicalize().unwrap_or(file);
    if file.is_dir() {
        return Err(err("IS_DIRECTORY", format!("{path} is a folder"), "Include the file name."));
    }
    let created = missing_parents(&file);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let old = fs::metadata(&file).ok();
    let backup = if old.is_some() { Some(discard(&file, backups)?) } else { None };
    if let Err(e) = fs::write(&file, content) {
        if let Some(b) = &backup {
            restore(b, &file)?;
        }
        return Err(e.into());
    }
    if let Some(old) = old {
        let _ = fs::set_permissions(&file, old.permissions());
    }
    Ok(Change::Written { path: path.into(), content: content.into(), backup, created })
}

pub fn move_file(access: &Access, from: &str, to: &str) -> Result<Change, ToolError> {
    let src = access.resolve(from, Need::Write)?;
    let dst = access.resolve(to, Need::Write)?;
    if access.holds_shared_folder(&src) {
        return Err(ToolError { code: "INVALID", message: "Cannot move a shared folder itself".into(), hint: None });
    }
    if !present(&src) {
        return Err(err("NOT_FOUND", format!("No file at {from}"), "Check the name with list_dir."));
    }
    if present(&dst) {
        return Err(err("ALREADY_EXISTS", format!("{to} already exists"), "Pick another name, or include the file name if 'to' is a folder."));
    }
    let created = missing_parents(&dst);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(src, dst)?;
    Ok(Change::Moved { from: from.into(), to: to.into(), created })
}

pub fn delete_file(access: &Access, backups: &Path, path: &str) -> Result<Change, ToolError> {
    let file = access.resolve(path, Need::Write)?;
    let Ok(meta) = fs::symlink_metadata(&file) else {
        return Err(err("NOT_FOUND", format!("No file at {path}"), "Check the name with list_dir."));
    };
    if meta.is_dir() {
        return Err(err("IS_DIRECTORY", format!("{path} is a folder"), "Only files can be deleted."));
    }
    Ok(Change::Deleted { path: path.into(), backup: discard(&file, backups)? })
}

// Undoes changes, newest first, and returns the paths that couldn't be restored.
// It never overwrites: a file the user has edited or replaced since then stays as it is.
pub fn undo(access: &Access, changes: Vec<Change>) -> Vec<String> {
    let mut failed = Vec::new();
    for change in changes.into_iter().rev() {
        let (path, ok, created) = match change {
            Change::Moved { from, to, created } => {
                let ok = move_file(access, &to, &from).is_ok();
                (to, ok, created)
            }
            Change::Written { path, content, backup, created } => {
                let ok = undo_write(access, &path, &content, backup.as_deref()).is_ok();
                (path, ok, created)
            }
            Change::Deleted { path, backup } => {
                let ok = undo_delete(access, &path, &backup).is_ok();
                (path, ok, Vec::new())
            }
        };
        if !ok {
            failed.push(path);
        }
        for dir in created {
            // Only removes empty folders; anything put there since stays.
            let _ = fs::remove_dir(dir);
        }
    }
    failed
}

fn undo_write(access: &Access, path: &str, content: &str, backup: Option<&Path>) -> Result<(), ToolError> {
    let file = access.resolve(path, Need::Write)?.canonicalize()?;
    if fs::read(&file)? != content.as_bytes() {
        return Err(ToolError { code: "CHANGED", message: format!("{path} was changed since"), hint: None });
    }
    to_trash(&file).map_err(|message| ToolError { code: "TRASH_FAILED", message, hint: None })?;
    if let Some(backup) = backup {
        restore(backup, &file)?;
    }
    Ok(())
}

fn undo_delete(access: &Access, path: &str, backup: &Path) -> Result<(), ToolError> {
    let file = access.resolve(path, Need::Write)?;
    if present(&file) {
        return Err(ToolError { code: "ALREADY_EXISTS", message: format!("{path} already exists"), hint: None });
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(restore(backup, &file)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Folder;

    // A workspace next to a file and a folder the agent must never reach.
    struct Fixture {
        base: PathBuf,
        ws: PathBuf,
        a: Access,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().canonicalize().unwrap().join(format!("deskmate-rs-{}-{name}", std::process::id()));
            let ws = base.join("ws");
            fs::create_dir_all(ws.join("docs")).unwrap();
            fs::create_dir_all(base.join("ws-private")).unwrap();
            fs::write(base.join("secret.txt"), "nope").unwrap();
            fs::write(ws.join("a.txt"), "A").unwrap();
            let a = Access { home: base.clone(), folders: vec![Folder { path: ws.clone(), writable: true }] };
            Fixture { base, ws, a }
        }

        fn bak(&self) -> PathBuf {
            self.base.join("backups")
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
            assert_eq!(code(f.a.resolve(p, Need::Write)), "NOT_ALLOWED", "{p}");
        }
        assert_eq!(code(f.a.resolve("docs/../new/b.txt", Need::Write)), "ok");
    }

    #[cfg(unix)]
    #[test]
    fn guard_refuses_links_that_lead_outside() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new("links");
        symlink(&f.base, f.ws.join("link")).unwrap();
        symlink(f.base.join("new.txt"), f.ws.join("dangling")).unwrap();
        assert_eq!(code(read_file(&f.a, "link/secret.txt", None)), "NOT_ALLOWED");
        assert_eq!(code(write_file(&f.a, &f.bak(), "link/x.txt", "x")), "NOT_ALLOWED");
        assert_eq!(code(write_file(&f.a, &f.bak(), "dangling", "x")), "NOT_ALLOWED");
        assert!(!f.base.join("new.txt").exists());
    }

    #[test]
    fn lists_reads_and_writes() {
        let f = Fixture::new("rw");
        assert_eq!(list_dir(&f.a, ".").unwrap(), "a.txt\ndocs/");
        assert_eq!(list_dir(&f.a, "docs").unwrap(), "(empty)");
        assert_eq!(code(list_dir(&f.a, "nope")), "NOT_FOUND");
        write_file(&f.a, &f.bak(), "docs/sub/b.md", "你好").unwrap();
        assert_eq!(read_file(&f.a, "docs/sub/b.md", None).unwrap(), "你好");
        assert_eq!(code(read_file(&f.a, "docs", None)), "IS_DIRECTORY");
        assert_eq!(code(read_file(&f.a, "nope", None)), "NOT_FOUND");
        fs::write(f.ws.join("img"), [0xff, 0x00, 0x01]).unwrap();
        assert_eq!(code(read_file(&f.a, "img", None)), "NOT_TEXT");
        fs::write(f.ws.join("report.docx"), "%PDF-1.7\n").unwrap();
        let e = read_file(&f.a, "report.docx", None).unwrap_err();
        assert_eq!(e.code, "UNSUPPORTED_TYPE");
        assert!(e.message.contains("a PDF document"));
    }

    #[test]
    fn approval_covers_one_file_not_its_name() {
        let f = Fixture::new("approved");
        let id = |p: &str| file_id(&f.a, p).unwrap();
        let check = |p: &str, approved: &Option<String>| code(check_approved(&f.a, p, approved.as_deref()));
        fs::write(f.ws.join("thesis.txt"), "T").unwrap();
        let old = id("a.txt");
        assert_eq!(check("a.txt", &old), "ok");
        assert_eq!(check("a.txt", &None), "CHANGED");

        // Same name, other file. Same size too, so only the file number or time can tell.
        move_file(&f.a, "a.txt", "keep.txt").unwrap();
        assert_eq!(check("a.txt", &old), "ok"); // nothing there to lose
        move_file(&f.a, "thesis.txt", "a.txt").unwrap();
        assert_eq!(check("a.txt", &old), "CHANGED");
        assert_eq!(id("keep.txt"), old);

        // Edited while the question was open.
        let before = id("a.txt");
        fs::write(f.ws.join("a.txt"), "T, longer").unwrap();
        assert_eq!(check("a.txt", &before), "CHANGED");

        // A file that appeared after the check that found none.
        assert_eq!(id("new.txt"), None);
        fs::write(f.ws.join("new.txt"), "mine").unwrap();
        assert_eq!(check("new.txt", &None), "CHANGED");
    }

    #[test]
    fn pages_long_files() {
        let f = Fixture::new("pages");
        let long: Vec<String> = (1..=1000).map(|i| format!("line {i}")).collect();
        fs::write(f.ws.join("long.txt"), long.join("\n")).unwrap();
        let first = read_file(&f.a, "long.txt", None).unwrap();
        assert!(first.contains("line 400\n[lines 1-400 of 1000; call again with offset=401"));
        assert!(read_file(&f.a, "long.txt", Some(990)).unwrap().ends_with("line 1000"));
        assert_eq!(read_file(&f.a, "long.txt", Some(5000)).unwrap(), "");
    }

    #[test]
    fn moves_without_overwriting_and_deletes_only_files() {
        let f = Fixture::new("move");
        fs::write(f.ws.join("b.txt"), "B").unwrap();
        assert_eq!(code(move_file(&f.a, "a.txt", "b.txt")), "ALREADY_EXISTS");
        assert_eq!(code(move_file(&f.a, "a.txt", "docs")), "ALREADY_EXISTS");
        assert_eq!(code(move_file(&f.a, "a.txt", "../a.txt")), "NOT_ALLOWED");
        assert_eq!(code(move_file(&f.a, "nope", "c.txt")), "NOT_FOUND");
        assert_eq!(code(move_file(&f.a, ".", "x")), "INVALID");
        move_file(&f.a, "a.txt", "archive/2026/a.txt").unwrap();
        assert_eq!(fs::read_to_string(f.ws.join("archive/2026/a.txt")).unwrap(), "A");
        assert!(!f.ws.join("a.txt").exists());

        assert_eq!(code(delete_file(&f.a, &f.bak(), "docs")), "IS_DIRECTORY");
        assert_eq!(code(delete_file(&f.a, &f.bak(), "../secret.txt")), "NOT_ALLOWED");
        delete_file(&f.a, &f.bak(), "b.txt").unwrap();
        assert_eq!(code(delete_file(&f.a, &f.bak(), "b.txt")), "NOT_FOUND");
    }

    #[test]
    fn undo_restores_files_and_removes_only_folders_it_created() {
        let f = Fixture::new("undo");
        fs::write(f.ws.join("b.txt"), "B").unwrap();
        let moves = vec![
            move_file(&f.a, "a.txt", "x/y/a.txt").unwrap(),
            move_file(&f.a, "b.txt", "x/b.txt").unwrap(),
            move_file(&f.a, "x/b.txt", "docs/c.txt").unwrap(),
        ];
        assert!(undo(&f.a, moves).is_empty());
        assert_eq!(list_dir(&f.a, ".").unwrap(), "a.txt\nb.txt\ndocs/");
        assert_eq!(fs::read_to_string(f.ws.join("b.txt")).unwrap(), "B");
    }

    #[test]
    fn undo_restores_deleted_and_overwritten_files() {
        let f = Fixture::new("undo-content");
        let read = |p: &str| fs::read_to_string(f.ws.join(p)).unwrap();
        fs::write(f.ws.join("b.txt"), "B").unwrap();
        let changes = vec![
            write_file(&f.a, &f.bak(), "a.txt", "second").unwrap(),
            write_file(&f.a, &f.bak(), "a.txt", "third").unwrap(),
            delete_file(&f.a, &f.bak(), "b.txt").unwrap(),
            move_file(&f.a, "a.txt", "b.txt").unwrap(),
            write_file(&f.a, &f.bak(), "new/n.txt", "N").unwrap(),
        ];
        assert_eq!((read("b.txt"), read("new/n.txt")), ("third".into(), "N".into()));
        assert!(undo(&f.a, changes).is_empty());
        assert_eq!((read("a.txt"), read("b.txt")), ("A".into(), "B".into()));
        assert_eq!(list_dir(&f.a, ".").unwrap(), "a.txt\nb.txt\ndocs/");
    }

    #[test]
    fn undo_keeps_what_the_user_changed_since() {
        let f = Fixture::new("undo-edited");
        let changes = vec![
            delete_file(&f.a, &f.bak(), "a.txt").unwrap(),
            write_file(&f.a, &f.bak(), "b.txt", "draft").unwrap(),
        ];
        fs::write(f.ws.join("a.txt"), "mine").unwrap();
        fs::write(f.ws.join("b.txt"), "draft, edited").unwrap();
        assert_eq!(undo(&f.a, changes), ["b.txt", "a.txt"]);
        assert_eq!(fs::read_to_string(f.ws.join("a.txt")).unwrap(), "mine");
        assert_eq!(fs::read_to_string(f.ws.join("b.txt")).unwrap(), "draft, edited");
    }

    #[test]
    fn writing_never_replaces_a_folder() {
        let f = Fixture::new("write-dir");
        assert_eq!(code(write_file(&f.a, &f.bak(), "docs", "x")), "IS_DIRECTORY");
        assert!(f.ws.join("docs").is_dir());
    }

    #[test]
    fn undo_never_overwrites_and_reports_what_it_could_not_restore() {
        let f = Fixture::new("undo-fail");
        fs::write(f.ws.join("b.txt"), "B").unwrap();
        let moves = vec![move_file(&f.a, "a.txt", "x/a.txt").unwrap(), move_file(&f.a, "b.txt", "x/b.txt").unwrap()];
        fs::write(f.ws.join("a.txt"), "new").unwrap();
        assert_eq!(undo(&f.a, moves), ["x/a.txt"]);
        assert_eq!(fs::read_to_string(f.ws.join("a.txt")).unwrap(), "new");
        assert_eq!(fs::read_to_string(f.ws.join("x/a.txt")).unwrap(), "A");
        assert!(f.ws.join("b.txt").exists());
    }

    #[test]
    fn shared_folders_are_reached_by_full_path_and_respect_read_only() {
        let mut f = Fixture::new("shared");
        let desk = f.base.join("Desktop");
        fs::create_dir_all(desk.join("work")).unwrap();
        fs::write(desk.join("d.txt"), "D").unwrap();
        let full = desk.join("d.txt").to_string_lossy().into_owned();
        assert_eq!(code(read_file(&f.a, &full, None)), "NOT_ALLOWED");

        f.a.folders.push(Folder { path: desk.clone(), writable: false });
        assert_eq!(read_file(&f.a, &full, None).unwrap(), "D");
        assert_eq!(read_file(&f.a, "~/Desktop/d.txt", None).unwrap(), "D");
        assert_eq!(code(write_file(&f.a, &f.bak(), &full, "x")), "READ_ONLY");
        assert_eq!(code(delete_file(&f.a, &f.bak(), &full)), "READ_ONLY");
        assert_eq!(code(move_file(&f.a, &full, "d.txt")), "READ_ONLY");
        assert_eq!(code(move_file(&f.a, "a.txt", "~/Desktop/a.txt")), "READ_ONLY");
        assert_eq!(code(read_file(&f.a, "~/secret.txt", None)), "NOT_ALLOWED");

        // The innermost shared folder decides, and can't be moved away with its parent.
        f.a.folders[1].writable = true;
        f.a.folders.push(Folder { path: desk.join("work"), writable: false });
        assert_eq!(code(write_file(&f.a, &f.bak(), "~/Desktop/work/x.txt", "x")), "READ_ONLY");
        assert_eq!(code(move_file(&f.a, "~/Desktop/work", "w")), "READ_ONLY");
        assert_eq!(code(move_file(&f.a, "~/Desktop", "w")), "INVALID");
        move_file(&f.a, "~/Desktop/d.txt", "d.txt").unwrap();
    }

    #[test]
    fn hidden_files_are_invisible() {
        let f = Fixture::new("hidden");
        fs::write(f.ws.join(".env.local"), "KEY=1").unwrap();
        assert_eq!(list_dir(&f.a, ".").unwrap(), "a.txt\ndocs/");
        assert_eq!(code(read_file(&f.a, ".env.local", None)), "HIDDEN");
        assert_eq!(code(write_file(&f.a, &f.bak(), ".git/config", "x")), "HIDDEN");
        assert_eq!(code(move_file(&f.a, ".env.local", "env.txt")), "HIDDEN");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(f.ws.join(".env.local"), f.ws.join("plain")).unwrap();
            assert_eq!(code(read_file(&f.a, "plain", None)), "HIDDEN");
        }
    }

    #[test]
    fn output_size_is_limited() {
        let f = Fixture::new("limits");
        fs::write(f.ws.join("one.txt"), "字".repeat(50_000)).unwrap();
        let one = read_file(&f.a, "one.txt", None).unwrap();
        assert!(one.ends_with("[line 1 cut at 40000 characters]") && one.chars().count() < 40_100);
        fs::write(f.ws.join("wide.txt"), vec!["x".repeat(999); 100].join("\n")).unwrap();
        assert!(read_file(&f.a, "wide.txt", None).unwrap().ends_with("[lines 1-40 of 100; call again with offset=41 for more]"));
        fs::File::create(f.ws.join("big")).unwrap().set_len(MAX_FILE_BYTES + 1).unwrap();
        assert_eq!(code(read_file(&f.a, "big", None)), "TOO_LARGE");
        for i in 0..600 {
            fs::write(f.ws.join(format!("docs/{i}")), "").unwrap();
        }
        assert!(list_dir(&f.a, "docs").unwrap().ends_with("[first 500 of 600 entries]"));
    }
}
