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
use crate::fs_tools::{check_approved, plan_delete, plan_move, plan_write, step, Change, Found, ToolError};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum State {
    Started,
    Known(Found),
    Undoing,
    // The undo didn't work. Stays until it does or the user gives up on it.
    Failed(Found),
    // Undone, given up, or reported to the user as uncertain.
    Closed,
}

impl State {
    // Is there something to undo or to tell the user?
    fn open(self) -> bool {
        matches!(self, State::Known(Found::Done | Found::Half | Found::Unsure) | State::Failed(_))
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
    // Files an earlier undo could not restore. If there are any, `count` is their number.
    pub failed: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Failure {
    pub path: String,
    // Where it was before the task.
    pub origin: PathBuf,
    pub code: &'static str,
    // Where it is, as far as that is certain: a file that could not be moved back.
    pub now: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct Back {
    pub path: String,
    // Where the file is after the undo. None if the task had created it: it went to the trash.
    pub now: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize)]
pub struct Undone {
    // Steps undone; `back` has the files, and several steps may concern one.
    pub restored: usize,
    pub back: Vec<Back>,
    pub failed: Vec<Failure>,
    pub unsure: Vec<String>,
}

impl Undone {
    // Goes on with a file from where undoing a later step has put it.
    fn note(&mut self, undone: &Change) {
        let (after, before) = undone.places_undone();
        let mut known = false;
        for back in &mut self.back {
            let Some(rest) = back.now.as_deref().zip(after).and_then(|(now, after)| now.strip_prefix(after).ok()) else { continue };
            // Joining nothing would add a slash.
            let same = rest.as_os_str().is_empty();
            back.now = before.map(|b| if same { b.into() } else { b.join(rest) });
            known |= same;
        }
        if !known {
            self.back.push(Back { path: undone.name().into(), now: before.map(Path::to_path_buf) });
        }
    }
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
            // Written again when it changed; the last one counts.
            Line::Item(item) => match items.iter_mut().find(|i| i.n == item.n) {
                Some(known) => *known = item,
                None => items.push(item),
            },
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
    // Finds out how the last run ended and keeps its last task that can be undone, and whatever
    // could not be undone when the user tried; other backups go, so they don't pile up. Those
    // files are still in the trash.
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
            // An undo that broke off counts as failed, so it can be tried again.
            let retry = item.state == State::Undoing && matches!(found, Found::Done | Found::Half);
            item.state = if retry { State::Failed(found) } else { State::Known(found) };
        }
        let last = items.iter().filter(|i| i.state.open()).map(|i| i.task).max();
        items.retain(|i| matches!(i.state, State::Failed(_)) || (Some(i.task) == last && i.state != State::Closed));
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

    // `approved`: the file the user was asked about, if there was one; see file_id.
    pub fn write(&mut self, access: &Access, path: &str, content: &str, approved: Option<&str>) -> Result<(), ToolError> {
        // Checked after planning: from then on, perform() makes sure that it is still the planned file.
        let change = plan_write(access, &self.dir.join("backups"), path, content)?;
        check_approved(access, path, approved)?;
        step("approved");
        self.run(change)
    }

    pub fn move_file(&mut self, access: &Access, from: &str, to: &str) -> Result<(), ToolError> {
        self.run(plan_move(access, from, to)?)
    }

    pub fn delete(&mut self, access: &Access, path: &str, approved: Option<&str>) -> Result<(), ToolError> {
        let change = plan_delete(access, &self.dir.join("backups"), path)?;
        check_approved(access, path, approved)?;
        step("approved");
        self.run(change)
    }

    fn run(&mut self, change: Change) -> Result<(), ToolError> {
        let mut item = Item { n: self.number(), task: self.task, chat: self.chat.clone(), change, state: State::Started };
        let save = |item: &Item| {
            self.append(&LineRef::Item(item), true).map_err(|e| ToolError {
                code: "LOG_FAILED",
                message: format!("Could not save the undo information, so nothing was changed: {e}"),
                hint: Some("Don't retry. Tell the user; the disk may be full."),
            })
        };
        save(&item)?;
        step("planned");
        if item.change.make()? {
            save(&item).inspect_err(|_| item.change.abandon())?;
            step("saved");
        }
        let result = item.change.perform();
        step("performed");
        // A step that failed may still have done something.
        let found = if result.is_ok() { Found::Done } else { item.change.look() };
        self.items.push(item);
        self.note(self.items.len() - 1, State::Known(found));
        result
    }

    // The newest task with something to undo or to report, after older ones whose undo has failed.
    pub fn offers(&self) -> Vec<Last> {
        let mut offers: Vec<Last> = Vec::new();
        for item in self.items.iter().filter(|i| i.state.open()) {
            if offers.last().is_none_or(|o| o.task != item.task) {
                offers.push(Last { task: item.task, chat: item.chat.clone(), count: 0, unsure: Vec::new(), failed: Vec::new() });
            }
            let offer = offers.last_mut().unwrap();
            let name = item.change.name().to_string();
            match item.state {
                State::Known(Found::Unsure) => offer.unsure.push(name),
                State::Failed(_) => {
                    offer.count += 1;
                    offer.failed.push(name);
                }
                _ => offer.count += 1,
            }
        }
        let newest = offers.last().map(|o| o.task);
        offers.retain(|o| Some(o.task) == newest || !o.failed.is_empty());
        offers
    }

    // The user no longer wants what could not be undone. Its backups go at the next start.
    pub fn give_up(&mut self, task: u64) {
        for i in 0..self.items.len() {
            if self.items[i].task == task && matches!(self.items[i].state, State::Failed(_)) {
                self.note(i, State::Closed);
            }
        }
    }

    // Undoes a task, newest change first.
    pub fn undo(&mut self, access: &Access, task: u64) -> Undone {
        let mut result = Undone::default();
        let doubtful: Vec<Change> =
            self.items.iter().filter(|i| i.task == task && i.state == State::Known(Found::Unsure)).map(|i| i.change.clone()).collect();
        let mut stuck: Vec<Change> = Vec::new();
        for i in (0..self.items.len()).rev().filter(|&i| self.items[i].task == task).collect::<Vec<_>>() {
            let (State::Known(found) | State::Failed(found)) = self.items[i].state else { continue };
            let change = self.items[i].change.clone();
            let name = change.name().to_string();
            if found == Found::NotDone {
                change.remove_folders();
            } else if doubtful.iter().any(|d| d.overlaps(&change)) {
                // Earlier steps on the same file could only be undone by touching it.
                if !result.unsure.contains(&name) {
                    result.unsure.push(name);
                }
            } else if stuck.iter().any(|s| s.overlaps(&change)) {
                // A later step on the same file has to be undone first.
                result.failed.push(Failure { path: name, origin: change.origin().into(), code: "WAITS", now: change.still_moved() });
                stuck.push(change);
                self.note(i, State::Failed(found));
                continue;
            } else {
                self.note(i, State::Undoing);
                step("undo-planned");
                let undone = change.undo(access, found == Found::Half);
                step("undo-performed");
                match undone {
                    Ok(()) => {
                        result.restored += 1;
                        result.note(&change);
                        self.follow(i, &change);
                    }
                    Err(e) => {
                        result.failed.push(Failure { path: name, origin: change.origin().into(), code: e.code, now: change.still_moved() });
                        let found = if change.half_undone() { Found::Half } else { found };
                        stuck.push(change);
                        self.note(i, State::Failed(found));
                        continue;
                    }
                }
            }
            self.note(i, State::Closed);
        }
        result
    }

    fn follow(&mut self, before: usize, undone: &Change) {
        for i in 0..before {
            if self.items[i].change.follow(undone) {
                let _ = self.append(&LineRef::Item(&self.items[i]), false);
            }
        }
    }
}

#[cfg(test)]
#[path = "undo_log_tests.rs"]
mod tests;
