// Remembers every file change, so the user can undo a task, also after a crash or a power cut.
// Each step is written to `undo.jsonl` before it starts and noted there when it is over. At the
// next start, steps without that note are compared with what is on the disk; if someone else
// changed the file in between, the log says "unsure" and nobody touches it.
// `backups` holds the files that were replaced or deleted.
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::access::Access;
use crate::fs_tools::{plan_delete, plan_move, plan_write, step, Change, Found, ToolError};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum State {
    Started,
    Known(Found),
    Undoing,
    // Undone, or reported to the user as impossible to undo.
    Closed,
}

impl State {
    // Is there something to undo or to tell the user?
    fn open(self) -> bool {
        matches!(self, State::Known(Found::Done | Found::Half | Found::Unsure))
    }
}

#[derive(Serialize, Deserialize)]
struct Item {
    n: u64,
    task: u64,
    chat: String,
    change: Change,
    state: State,
}

// One line of the file.
#[derive(Deserialize)]
enum Line {
    Item(Item),
    State(u64, State),
}
#[derive(Serialize)]
enum LineRef<'a> {
    Item(&'a Item),
    State(u64, State),
}

pub struct Log {
    dir: PathBuf,
    items: Vec<Item>,
    next: u64,
    task: u64,
    chat: String,
}

#[derive(Debug, Serialize)]
pub struct Last {
    pub task: u64,
    pub chat: String,
    pub count: usize,
    // Files of steps that may or may not have happened.
    pub unsure: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Undone {
    pub restored: usize,
    pub failed: Vec<String>,
    pub unsure: Vec<String>,
}

fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true);
    // It holds the text of files, so keep it private to this user.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn read(text: &str) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    // Skips lines that don't parse, such as one cut off by a crash.
    for line in text.lines().filter_map(|l| serde_json::from_str(l).ok()) {
        match line {
            Line::Item(item) => items.push(item),
            Line::State(n, state) => {
                if let Some(item) = items.iter_mut().find(|i| i.n == n) {
                    item.state = state;
                }
            }
        }
    }
    items
}

impl Log {
    // Finds out how the last run ended and keeps its last task that can be undone; backups of
    // earlier ones go, so they don't pile up. Those files are still in the trash.
    pub fn open(dir: &Path) -> Log {
        let mut log = Log { dir: dir.into(), items: Vec::new(), next: 1, task: 0, chat: String::new() };
        let text = match fs::read(log.file()) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(_) => return log, // can't read it now, so leave everything as it is
        };
        let mut items = read(&text);
        log.next = items.iter().map(|i| i.n.max(i.task)).max().unwrap_or(0) + 1;
        for item in &mut items {
            let found = match item.state {
                State::Started => item.change.look(),
                State::Undoing => item.change.look_after_undo(),
                _ => continue,
            };
            item.change.clean_up();
            item.state = State::Known(found);
        }
        let last = items.iter().filter(|i| i.state.open()).map(|i| i.task).max();
        items.retain(|i| Some(i.task) == last && i.state != State::Closed);
        log.items = items;
        if log.rewrite().is_ok() {
            log.drop_old_backups();
        }
        log
    }

    fn file(&self) -> PathBuf {
        self.dir.join("undo.jsonl")
    }

    fn rewrite(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let temp = self.dir.join("undo.jsonl.new");
        let mut f = private().write(true).truncate(true).open(&temp)?;
        for item in &self.items {
            writeln!(f, "{}", serde_json::to_string(&LineRef::Item(item))?)?;
        }
        f.sync_all()?;
        fs::rename(temp, self.file())
    }

    fn drop_old_backups(&self) {
        let used: HashSet<&Path> = self.items.iter().filter_map(|i| i.change.backup()).collect();
        for entry in fs::read_dir(self.dir.join("backups")).into_iter().flatten().flatten() {
            if !used.contains(entry.path().as_path()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    // `sync`: only return once it is really on the disk.
    fn append(&self, line: &LineRef, sync: bool) -> std::io::Result<()> {
        // Starts with the line break, in case the line before was cut off.
        let text = format!("\n{}", serde_json::to_string(line)?);
        let mut f = private().append(true).open(self.file())?;
        f.write_all(text.as_bytes())?;
        if sync { f.sync_all() } else { Ok(()) }
    }

    // A lost note does no harm: the next start looks at the disk instead.
    fn note(&mut self, i: usize, state: State) {
        self.items[i].state = state;
        let _ = self.append(&LineRef::State(self.items[i].n, state), state == State::Undoing);
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    pub fn begin(&mut self, chat: &str) -> u64 {
        self.task = self.number();
        self.chat = chat.into();
        self.task
    }

    pub fn write(&mut self, access: &Access, path: &str, content: &str) -> Result<(), ToolError> {
        self.run(plan_write(access, &self.dir.join("backups"), path, content)?)
    }

    pub fn move_file(&mut self, access: &Access, from: &str, to: &str) -> Result<(), ToolError> {
        self.run(plan_move(access, from, to)?)
    }

    pub fn delete(&mut self, access: &Access, path: &str) -> Result<(), ToolError> {
        self.run(plan_delete(access, &self.dir.join("backups"), path)?)
    }

    fn run(&mut self, change: Change) -> Result<(), ToolError> {
        let item = Item { n: self.number(), task: self.task, chat: self.chat.clone(), change, state: State::Started };
        self.append(&LineRef::Item(&item), true).map_err(|e| ToolError {
            code: "LOG_FAILED",
            message: format!("Could not save the undo information, so nothing was changed: {e}"),
            hint: Some("Don't retry. Tell the user; the disk may be full."),
        })?;
        step("planned");
        let result = item.change.perform();
        step("performed");
        // A step that failed may still have done something.
        let found = if result.is_ok() { Found::Done } else { item.change.look() };
        self.items.push(item);
        self.note(self.items.len() - 1, State::Known(found));
        result
    }

    // The newest task with something to undo or to report.
    pub fn last(&self) -> Option<Last> {
        let last = self.items.iter().filter(|i| i.state.open()).max_by_key(|i| i.task)?;
        let (unsure, sure): (Vec<&Item>, Vec<&Item>) =
            self.items.iter().filter(|i| i.task == last.task && i.state.open()).partition(|i| i.state == State::Known(Found::Unsure));
        let unsure = unsure.iter().map(|i| i.change.name().to_string()).collect();
        Some(Last { task: last.task, chat: last.chat.clone(), count: sure.len(), unsure })
    }

    // Undoes a task, newest change first.
    pub fn undo(&mut self, access: &Access, task: u64) -> Undone {
        let mut result = Undone::default();
        let doubtful: Vec<Change> =
            self.items.iter().filter(|i| i.task == task && i.state == State::Known(Found::Unsure)).map(|i| i.change.clone()).collect();
        for i in (0..self.items.len()).rev().filter(|&i| self.items[i].task == task).collect::<Vec<_>>() {
            let State::Known(found) = self.items[i].state else { continue };
            let change = self.items[i].change.clone();
            let name = change.name().to_string();
            if found == Found::NotDone {
                change.remove_folders();
            } else if doubtful.iter().any(|d| d.overlaps(&change)) {
                // Earlier steps on the same file could only be undone by touching it.
                if !result.unsure.contains(&name) {
                    result.unsure.push(name);
                }
            } else {
                self.note(i, State::Undoing);
                step("undo-planned");
                let undone = change.undo(access, found == Found::Half);
                step("undo-performed");
                match undone {
                    Ok(()) => result.restored += 1,
                    Err(_) => result.failed.push(name),
                }
            }
            self.note(i, State::Closed);
        }
        result
    }
}

#[cfg(test)]
#[path = "undo_log_tests.rs"]
mod tests;
