use super::*;
use crate::access::Folder;
use crate::fs_tools::{disk, file_id};
use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

struct Fixture {
    base: PathBuf,
    ws: PathBuf,
    a: Access,
}

// Everything in the workspace: files with their contents, folders as None.
type Tree = BTreeMap<String, Option<String>>;

fn access(base: &Path) -> Access {
    Access { home: base.into(), folders: vec![Folder { path: base.join("ws"), writable: true }] }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!("deskmate-log-{}-{name}", std::process::id()));
        let ws = base.join("ws");
        fs::create_dir_all(ws.join("docs")).unwrap();
        fs::write(ws.join("a.txt"), "A").unwrap();
        fs::write(ws.join("b.txt"), "B").unwrap();
        Fixture { a: access(&base), base, ws }
    }
    // Opening again is what a restart does.
    fn open(&self) -> Log {
        Log::open(&self.base.join("data"))
    }
    fn tree(&self) -> Tree {
        fn walk(dir: &Path, root: &Path, out: &mut Tree) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let name = p.strip_prefix(root).unwrap().to_str().unwrap().to_string();
                if p.is_dir() {
                    out.insert(name, None);
                    walk(&p, root, out);
                } else {
                    out.insert(name, Some(fs::read_to_string(&p).unwrap()));
                }
            }
        }
        let mut out = Tree::new();
        walk(&self.ws, &self.ws, &mut out);
        out
    }
    fn files(&self) -> Tree {
        self.tree().into_iter().filter(|(_, v)| v.is_some()).collect()
    }
    fn read(&self, p: &str) -> String {
        fs::read_to_string(self.ws.join(p)).unwrap()
    }
    // Runs `job` in another process that dies at `point`, as if the app had been killed there.
    fn crash(&self, job: &str, point: &str) {
        self.crash_on(0, job, point);
    }
    fn crash_on(&self, lacks: u8, job: &str, point: &str) {
        let out = child(&self.base, job).env("DISK_LACKS", lacks.to_string()).env("CRASH_AT", point).output().unwrap();
        assert!(!out.status.success(), "{job} never got to {point}");
    }
    fn backups(&self) -> Vec<PathBuf> {
        fs::read_dir(self.base.join("data/backups")).into_iter().flatten().map(|e| e.unwrap().path()).collect()
    }
    fn undo_last(&self) -> Undone {
        let mut log = self.open();
        let last = log.last().expect("nothing to undo");
        log.undo(&self.a, last.task)
    }
}

impl Log {
    fn last(&self) -> Option<Last> {
        self.offers().pop()
    }
    // With the user's approval for the file that is there.
    fn put(&mut self, a: &Access, path: &str, content: &str) -> Result<(), ToolError> {
        self.write(a, path, content, file_id(a, path)?.as_deref())
    }
    fn remove(&mut self, a: &Access, path: &str) -> Result<(), ToolError> {
        self.delete(a, path, file_id(a, path)?.as_deref())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn child(base: &Path, job: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "undo_log::tests::child_process"]).env("CRASH_BASE", base).env("CRASH_JOB", job);
    c
}

fn act(log: &mut Log, a: &Access, job: &str) {
    match job {
        "new" => log.put(a, "n/new.txt", "N").unwrap(),
        "replace" => log.put(a, "a.txt", "second").unwrap(),
        "delete" => log.remove(a, "a.txt").unwrap(),
        "move" => log.move_file(a, "a.txt", "m/a.txt").unwrap(),
        _ => panic!("{job}"),
    }
}

// Not a test by itself: the process that gets killed.
#[test]
fn child_process() {
    let (Ok(base), Ok(job)) = (std::env::var("CRASH_BASE"), std::env::var("CRASH_JOB")) else { return };
    let base = PathBuf::from(base);
    let a = access(&base);
    let mut log = Log::open(&base.join("data"));
    let task = log.begin("chat-1");
    if job == "many" {
        for i in 0.. {
            log.move_file(&a, &format!("many/{i}.txt"), &format!("moved/{i}.txt")).unwrap();
            log.put(&a, &format!("keep/{i}.txt"), "changed").unwrap();
        }
    }
    std::env::set_var("CRASH_OFF", "1");
    log.move_file(&a, "b.txt", "x/b.txt").unwrap();
    if let Some(job) = job.strip_prefix("undo-") {
        act(&mut log, &a, job);
        std::env::remove_var("CRASH_OFF");
        log.undo(&a, task);
    } else {
        std::env::remove_var("CRASH_OFF");
        act(&mut log, &a, &job);
    }
}

#[test]
fn a_task_can_be_undone_after_a_restart() {
    let f = Fixture::new("restart");
    let before = f.tree();
    {
        let mut log = f.open();
        log.begin("chat-1");
        log.put(&f.a, "a.txt", "second").unwrap();
        log.put(&f.a, "a.txt", "third").unwrap();
        log.remove(&f.a, "b.txt").unwrap();
        log.move_file(&f.a, "a.txt", "b.txt").unwrap();
        log.put(&f.a, "new/n.txt", "N").unwrap();
    }
    let last = f.open().last().unwrap();
    assert_eq!((last.chat.as_str(), last.count, last.unsure.len()), ("chat-1", 5, 0));
    // Starting twice in a row changes nothing.
    let r = f.undo_last();
    assert_eq!((r.restored, r.failed.len(), r.unsure.len()), (5, 0, 0));
    assert_eq!(f.tree(), before);
    assert!(f.open().last().is_none());
}

#[test]
fn killed_during_a_change() {
    for (job, points) in [
        ("new", &["planned", "temp", "saved", "linked", "performed"][..]),
        ("replace", &["planned", "temp", "saved", "backed-up", "trashed", "linked", "performed"]),
        ("delete", &["planned", "backed-up", "trashed", "performed"]),
        ("move", &["planned", "folders", "performed"]),
    ] {
        for point in points {
            let f = Fixture::new(&format!("kill-{job}-{point}"));
            let before = f.tree();
            f.crash(job, point);
            let r = f.undo_last();
            assert_eq!((failed(&r), r.unsure.len()), (vec![], 0), "{job} at {point}");
            assert_eq!(f.tree(), before, "{job} at {point}");
        }
    }
}

#[test]
fn killed_during_an_undo() {
    for (job, points) in [
        ("undo-new", &["undo-planned", "undo-trashed", "undo-performed"][..]),
        ("undo-replace", &["undo-planned", "undo-trashed", "linked", "undo-performed"]),
        ("undo-delete", &["undo-planned", "linked", "undo-performed"]),
        ("undo-move", &["undo-planned", "undo-performed"]),
    ] {
        for point in points {
            let f = Fixture::new(&format!("kill-{job}-{point}"));
            let before = f.files();
            f.crash(job, point);
            let r = f.undo_last();
            assert_eq!((failed(&r), r.unsure.len()), (vec![], 0), "{job} at {point}");
            // An empty folder may stay behind.
            assert_eq!(f.files(), before, "{job} at {point}");
        }
    }
}

// The real thing: SIGKILL at moments nobody chose.
#[test]
fn killed_at_random_moments() {
    for round in 0..15u64 {
        let f = Fixture::new(&format!("random-{round}"));
        for d in ["many", "keep"] {
            fs::create_dir_all(f.ws.join(d)).unwrap();
            for i in 0..400 {
                fs::write(f.ws.join(format!("{d}/{i}.txt")), format!("{d} {i}")).unwrap();
            }
        }
        let before = f.tree();
        let mut c = child(&f.base, "many").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        while !f.ws.join("moved/3.txt").exists() {
            assert!(c.try_wait().unwrap().is_none(), "the child ended by itself");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        std::thread::sleep(std::time::Duration::from_micros(round * 1700));
        c.kill().unwrap();
        c.wait().unwrap();
        let r = f.undo_last();
        assert_eq!((failed(&r), r.unsure.len()), (vec![], 0), "round {round}");
        assert!(r.restored > 3);
        assert_eq!(f.tree(), before, "round {round}");
    }
}

#[test]
fn says_so_when_it_cannot_tell_and_leaves_the_file_alone() {
    for (job, point) in [("replace", "trashed"), ("replace", "performed"), ("delete", "trashed"), ("new", "performed")] {
        let f = Fixture::new(&format!("unsure-{job}-{point}"));
        f.crash(job, point);
        let path = if job == "new" { "n/new.txt" } else { "a.txt" };
        fs::write(f.ws.join(path), "mine").unwrap();
        let last = f.open().last().unwrap();
        assert_eq!((last.count, last.unsure), (1, vec![path.to_string()]), "{job} at {point}");
        let r = f.undo_last();
        assert_eq!((r.restored, failed(&r), r.unsure.clone()), (1, vec![], vec![path.to_string()]), "{job} at {point}");
        assert_eq!((f.read(path), f.read("b.txt")), ("mine".into(), "B".into()));
        assert!(f.open().last().is_none());
    }
}

#[test]
fn steps_that_lead_to_an_uncertain_file_are_left_alone_too() {
    let f = Fixture::new("unsure-chain");
    {
        let mut log = f.open();
        log.begin("chat-1");
        log.move_file(&f.a, "b.txt", "a2.txt").unwrap();
        log.move_file(&f.a, "a.txt", "k.txt").unwrap();
        log.put(&f.a, "k.txt", "new").unwrap();
    }
    // As if killed before the last step was noted as done, and edited before the restart.
    let file = f.base.join("data/undo.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    fs::write(&file, lines[..lines.len() - 1].join("\n")).unwrap();
    fs::write(f.ws.join("k.txt"), "mine").unwrap();
    let r = f.undo_last();
    assert_eq!((r.restored, failed(&r), r.unsure.clone()), (1, vec![], vec!["k.txt".to_string()]));
    assert_eq!((f.read("k.txt"), f.read("b.txt")), ("mine".into(), "B".into()));
    assert!(!f.ws.join("a.txt").exists());
}

#[test]
fn never_overwrites_what_the_user_did_after_the_restart() {
    let f = Fixture::new("edited");
    {
        let mut log = f.open();
        log.begin("chat-1");
        log.remove(&f.a, "a.txt").unwrap();
        log.put(&f.a, "b.txt", "draft").unwrap();
    }
    let mut log = f.open();
    fs::write(f.ws.join("a.txt"), "mine").unwrap();
    fs::write(f.ws.join("b.txt"), "draft, edited").unwrap();
    let task = log.last().unwrap().task;
    let r = log.undo(&f.a, task);
    assert_eq!((r.restored, failed(&r)), (0, vec!["b.txt", "a.txt"]));
    assert_eq!((f.read("a.txt"), f.read("b.txt")), ("mine".into(), "draft, edited".into()));
}

#[test]
fn a_restart_keeps_only_the_last_task_that_changed_something() {
    let f = Fixture::new("last");
    {
        let mut log = f.open();
        let first = log.begin("chat-1");
        log.remove(&f.a, "a.txt").unwrap();
        let second = log.begin("chat-2");
        log.remove(&f.a, "b.txt").unwrap();
        log.begin("chat-3"); // only answered a question
        assert_eq!(log.last().unwrap().task, second);
        assert_ne!(first, second);
    }
    assert_eq!(f.open().last().unwrap().chat, "chat-2");
    assert_eq!(fs::read_dir(f.base.join("data/backups")).unwrap().count(), 1);
    f.undo_last();
    assert!(f.ws.join("b.txt").exists() && !f.ws.join("a.txt").exists());
    // New tasks never reuse a number.
    let mut log = f.open();
    log.begin("chat-4");
    log.remove(&f.a, "b.txt").unwrap();
    assert_eq!(f.open().last().unwrap().chat, "chat-4");
}

#[test]
fn within_a_session_older_tasks_can_be_undone_after_newer_ones() {
    let f = Fixture::new("stack");
    let before = f.tree();
    let mut log = f.open();
    let first = log.begin("chat-1");
    log.move_file(&f.a, "a.txt", "c.txt").unwrap();
    let second = log.begin("chat-1");
    log.put(&f.a, "c.txt", "new").unwrap();
    assert_eq!(log.undo(&f.a, second).restored, 1);
    assert_eq!(log.last().unwrap().task, first);
    assert_eq!(log.undo(&f.a, first).restored, 1);
    assert_eq!(log.undo(&f.a, first).restored, 0);
    assert_eq!(f.tree(), before);
}

#[test]
fn a_line_cut_off_by_a_crash_does_no_harm() {
    use std::io::Write;
    let f = Fixture::new("torn");
    {
        let mut log = f.open();
        log.begin("chat-1");
        log.remove(&f.a, "a.txt").unwrap();
    }
    let file = f.base.join("data/undo.jsonl");
    fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"{\"Item\":{\"n\":").unwrap();
    assert_eq!(f.open().last().unwrap().count, 1);
    f.undo_last();
    assert_eq!(f.read("a.txt"), "A");
}

#[test]
fn does_nothing_when_the_plan_cannot_be_saved() {
    let f = Fixture::new("no-log");
    let mut log = f.open();
    log.begin("chat-1");
    let file = f.base.join("data/undo.jsonl");
    let _ = fs::remove_file(&file);
    fs::create_dir_all(&file).unwrap(); // can't be opened for writing
    assert_eq!(log.remove(&f.a, "a.txt").unwrap_err().code, "LOG_FAILED");
    assert_eq!(f.read("a.txt"), "A");
}

fn failed(r: &Undone) -> Vec<&str> {
    r.failed.iter().map(|f| f.path.as_str()).collect()
}

fn read_only(dir: &Path, on: bool) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(if on { 0o555 } else { 0o755 })).unwrap();
}

#[test]
fn a_replaced_file_stays_until_the_old_version_is_ready_to_go_back() {
    let f = Fixture::new("retry-replace");
    let before = f.tree();
    let mut log = f.open();
    let task = log.begin("chat-1");
    log.put(&f.a, "a.txt", "second").unwrap();
    // The backup can't be read for now, or not all of it.
    let backup = f.backups().pop().unwrap();
    fs::rename(&backup, f.base.join("away")).unwrap();
    for partial in [false, true] {
        if partial {
            fs::write(&backup, "").unwrap();
        }
        let r = log.undo(&f.a, task);
        assert_eq!((r.restored, failed(&r)), (0, vec!["a.txt"]));
        assert_eq!(f.read("a.txt"), "second");
        assert_eq!(f.tree().len(), before.len(), "left something behind");
    }
    assert_eq!(log.last().unwrap().count, 1);
    drop(log);
    fs::rename(f.base.join("away"), &backup).unwrap();
    assert_eq!(f.undo_last().restored, 1);
    assert_eq!(f.tree(), before);
    assert!(f.open().last().is_none());
}

#[test]
fn a_failed_undo_can_be_tried_again() {
    for restart in [false, true] {
        let f = Fixture::new(&format!("retry-{restart}"));
        fs::write(f.ws.join("docs/d.txt"), "D").unwrap();
        fs::write(f.ws.join("docs/r.txt"), "R").unwrap();
        let before = f.tree();
        let mut log = f.open();
        let task = log.begin("chat-1");
        log.remove(&f.a, "docs/d.txt").unwrap();
        log.put(&f.a, "docs/r.txt", "second").unwrap();
        log.remove(&f.a, "a.txt").unwrap();
        read_only(&f.ws.join("docs"), true);
        let r = log.undo(&f.a, task);
        read_only(&f.ws.join("docs"), false);
        assert_eq!((r.restored, failed(&r)), (1, vec!["docs/r.txt", "docs/d.txt"]));
        assert_eq!((f.read("a.txt"), f.read("docs/r.txt")), ("A".into(), "second".into()));
        if restart {
            drop(log);
            log = f.open();
        }
        assert_eq!(log.last().unwrap().count, 2);
        let r = log.undo(&f.a, task);
        assert_eq!((r.restored, failed(&r)), (2, vec![]));
        assert_eq!(f.tree(), before);
        assert!(log.last().is_none());
    }
}

#[test]
fn steps_before_a_failed_one_wait_for_it() {
    let f = Fixture::new("retry-chain");
    let before = f.tree();
    let mut log = f.open();
    let task = log.begin("chat-1");
    log.put(&f.a, "a.txt", "second").unwrap();
    log.put(&f.a, "a.txt", "third").unwrap();
    log.move_file(&f.a, "a.txt", "c.txt").unwrap();
    log.move_file(&f.a, "b.txt", "a.txt").unwrap();
    fs::write(f.ws.join("b.txt"), "mine").unwrap(); // in the way of the last step's undo
    let r = log.undo(&f.a, task);
    assert_eq!((r.restored, failed(&r).len()), (0, 4));
    assert_eq!((f.read("a.txt"), f.read("b.txt"), f.read("c.txt")), ("B".into(), "mine".into(), "third".into()));
    fs::remove_file(f.ws.join("b.txt")).unwrap();
    assert_eq!(log.undo(&f.a, task).restored, 4);
    assert_eq!(f.tree(), before);
}

#[test]
fn undoing_a_move_leaves_another_file_alone() {
    let f = Fixture::new("moved-other");
    let before = f.files();
    let mut log = f.open();
    let task = log.begin("chat-1");
    log.move_file(&f.a, "a.txt", "m/a.txt").unwrap();
    fs::rename(f.ws.join("m/a.txt"), f.ws.join("kept.txt")).unwrap();
    fs::write(f.ws.join("m/a.txt"), "mine").unwrap();
    let r = log.undo(&f.a, task);
    assert_eq!((r.restored, failed(&r)), (0, vec!["m/a.txt"]));
    assert_eq!(f.read("m/a.txt"), "mine");
    assert!(!f.ws.join("a.txt").exists());
    // With the right file back in its place, it works.
    fs::remove_file(f.ws.join("m/a.txt")).unwrap();
    fs::rename(f.ws.join("kept.txt"), f.ws.join("m/a.txt")).unwrap();
    assert_eq!(log.undo(&f.a, task).restored, 1);
    assert_eq!(f.files(), before);
}

#[test]
fn undoing_a_move_still_works_after_an_edit() {
    let f = Fixture::new("moved-edited");
    let mut log = f.open();
    let task = log.begin("chat-1");
    log.move_file(&f.a, "a.txt", "m/a.txt").unwrap();
    log.move_file(&f.a, "docs", "m/docs").unwrap();
    fs::write(f.ws.join("m/a.txt"), "A, edited in place").unwrap();
    fs::write(f.ws.join("m/docs/new.txt"), "mine").unwrap();
    assert_eq!(log.undo(&f.a, task).restored, 2);
    assert_eq!((f.read("a.txt"), f.read("docs/new.txt")), ("A, edited in place".into(), "mine".into()));
}

// Backups are then copies, so what comes back is a new file with the old contents.
#[cfg(target_os = "linux")]
#[test]
fn moves_can_be_undone_when_the_backups_are_on_another_disk() {
    let f = Fixture::new("two-disks");
    let data = PathBuf::from(format!("/dev/shm/deskmate-log-{}", std::process::id()));
    let before = f.tree();
    let mut log = Log::open(&data);
    let task = log.begin("chat-1");
    log.move_file(&f.a, "a.txt", "m/a.txt").unwrap();
    log.move_file(&f.a, "m/a.txt", "c.txt").unwrap();
    log.put(&f.a, "c.txt", "second").unwrap();
    log.remove(&f.a, "c.txt").unwrap();
    let r = log.undo(&f.a, task);
    let _ = fs::remove_dir_all(&data);
    assert_eq!((r.restored, failed(&r)), (4, vec![]));
    assert_eq!(f.tree(), before);
}

#[test]
fn what_could_not_be_undone_outlives_newer_tasks_until_the_user_gives_up() {
    let f = Fixture::new("give-up");
    let mut log = f.open();
    let first = log.begin("chat-1");
    log.remove(&f.a, "a.txt").unwrap();
    fs::write(f.ws.join("a.txt"), "mine").unwrap();
    let r = log.undo(&f.a, first);
    assert_eq!((r.failed[0].code, r.failed[0].origin.as_path()), ("ALREADY_EXISTS", f.ws.join("a.txt").as_path()));
    log.begin("chat-2");
    log.remove(&f.a, "b.txt").unwrap();
    drop(log);
    let mut log = f.open();
    let offers = log.offers();
    assert_eq!(offers.iter().map(|o| (o.chat.as_str(), o.count, o.failed.len())).collect::<Vec<_>>(), [("chat-1", 1, 1), ("chat-2", 1, 0)]);
    log.give_up(first);
    drop(log);
    let log = f.open();
    assert_eq!(log.offers().len(), 1);
    assert_eq!(fs::read_dir(f.base.join("data/backups")).unwrap().count(), 1);
    assert_eq!(f.read("a.txt"), "mine");
}

// Logs written before marks had the birth time.
#[test]
fn a_move_in_an_older_log_can_still_be_undone() {
    let f = Fixture::new("old-log");
    let before = f.tree();
    {
        let mut log = f.open();
        log.begin("chat-1");
        log.move_file(&f.a, "a.txt", "m/a.txt").unwrap();
    }
    let file = f.base.join("data/undo.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    let start = text.find("\"mark\":\"").unwrap() + 8;
    let end = start + text[start..].find('"').unwrap();
    let short = text[start..end].rsplit_once(' ').unwrap().0;
    fs::write(&file, format!("{}{short}{}", &text[..start], &text[end..])).unwrap();
    assert_eq!(f.undo_last().restored, 1);
    assert_eq!(f.tree(), before);
}

#[test]
fn killed_while_trying_again_after_newer_tasks() {
    let f = Fixture::new("kill-retry");
    {
        let mut log = f.open();
        let first = log.begin("chat-1");
        log.remove(&f.a, "a.txt").unwrap();
        fs::write(f.ws.join("a.txt"), "mine").unwrap();
        log.undo(&f.a, first);
        log.begin("chat-2");
        log.remove(&f.a, "b.txt").unwrap();
        fs::remove_file(f.ws.join("a.txt")).unwrap();
        // As if killed right after starting on it again.
        log.note(0, State::Undoing);
    }
    let mut log = f.open();
    let offers = log.offers();
    assert_eq!(offers.iter().map(|o| o.chat.as_str()).collect::<Vec<_>>(), ["chat-1", "chat-2"]);
    assert_eq!(log.undo(&f.a, offers[0].task).restored, 1);
    assert_eq!(f.read("a.txt"), "A");
}

#[test]
fn a_lost_backup_is_never_mistaken_for_a_newer_one() {
    for restart in [false, true] {
        let f = Fixture::new(&format!("lost-backup-{restart}"));
        let mut log = f.open();
        let first = log.begin("chat-1");
        log.remove(&f.a, "a.txt").unwrap();
        fs::remove_file(f.backups().pop().unwrap()).unwrap();
        assert_eq!(log.undo(&f.a, first).failed[0].code, "NO_BACKUP");
        if restart {
            drop(log);
            log = f.open();
        }
        let second = log.begin("chat-2");
        log.remove(&f.a, "b.txt").unwrap(); // as long as a.txt
        assert_eq!(log.undo(&f.a, first).failed[0].code, "NO_BACKUP");
        assert!(!f.ws.join("a.txt").exists());
        assert_eq!(log.undo(&f.a, second).restored, 1);
        assert_eq!(f.read("b.txt"), "B");
    }
}

#[test]
fn a_backup_with_other_contents_is_not_restored() {
    let f = Fixture::new("other-backup");
    let mut log = f.open();
    let task = log.begin("chat-1");
    log.put(&f.a, "a.txt", "second").unwrap();
    let backup = f.backups().pop().unwrap();
    fs::remove_file(&backup).unwrap();
    fs::write(&backup, "X").unwrap(); // the right length
    assert_eq!(log.undo(&f.a, task).failed[0].code, "NO_BACKUP");
    assert_eq!(f.read("a.txt"), "second");
}

// Those had numbers for names, and copies from another disk didn't keep the date.
#[test]
fn backups_of_an_older_version_can_still_be_restored() {
    let f = Fixture::new("old-backups");
    let before = f.tree();
    {
        let mut log = f.open();
        log.begin("chat-1");
        log.put(&f.a, "a.txt", "second").unwrap();
    }
    let backup = f.backups().pop().unwrap();
    fs::remove_file(&backup).unwrap();
    fs::write(backup.with_file_name("0"), "A").unwrap();
    let file = f.base.join("data/undo.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    let name = backup.file_name().unwrap().to_str().unwrap();
    fs::write(&file, text.replace(&format!("backups/{name}"), "backups/0").replace(",\"dated\":true", "")).unwrap();
    assert_eq!(f.undo_last().restored, 1);
    assert_eq!(f.tree(), before);
}

#[test]
fn killed_on_a_disk_without_links() {
    for (job, points) in [
        ("new", &["temp", "saved", "no-link", "performed"][..]),
        ("replace", &["temp", "saved", "backed-up", "trashed", "no-link", "performed"]),
        ("delete", &["backed-up", "trashed", "performed"]),
        ("undo-replace", &["undo-planned", "undo-trashed", "no-link", "undo-performed"]),
        ("undo-delete", &["undo-planned", "no-link", "undo-performed"]),
    ] {
        for point in points {
            let f = Fixture::new(&format!("kill-simple-{job}-{point}"));
            let before = f.files();
            f.crash_on(1, job, point);
            disk::lacks(1);
            let r = f.undo_last();
            disk::lacks(0);
            assert_eq!((failed(&r), r.unsure.len()), (vec![], 0), "{job} at {point}");
            assert_eq!(f.files(), before, "{job} at {point}");
        }
    }
}

// The child can't move safely either, so this doesn't use its moves.
#[test]
fn a_copy_that_broke_off_can_be_tried_again() {
    let f = Fixture::new("broken-copy");
    let mut log = f.open();
    log.begin("chat-1");
    log.remove(&f.a, "a.txt").unwrap();
    // As if killed while copying it back.
    log.note(0, State::Undoing);
    drop(log);
    fs::write(f.ws.join("a.txt"), "").unwrap();
    disk::lacks(2);
    let r = f.undo_last();
    assert_eq!((r.restored, r.failed[0].code), (0, "ALREADY_EXISTS"));
    fs::remove_file(f.ws.join("a.txt")).unwrap();
    assert_eq!(f.undo_last().restored, 1);
    disk::lacks(0);
    assert_eq!(f.read("a.txt"), "A");
}

// Another program that still has the file open can change the linked backup too.
#[test]
fn a_backup_that_was_changed_in_place_is_not_restored() {
    let f = Fixture::new("changed-backup");
    let mut log = f.open();
    let task = log.begin("chat-1");
    log.remove(&f.a, "a.txt").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(f.backups().pop().unwrap(), "X").unwrap();
    assert_eq!(log.undo(&f.a, task).failed[0].code, "NO_BACKUP");
}

// Other programs don't wait: a sync tool may replace the file, an editor may save it.
#[test]
fn a_file_that_changed_after_the_user_agreed_is_left_alone() {
    for job in ["write", "delete"] {
        for point in ["approved", "planned", "temp", "backed-up"] {
            for replaced in [true, false] {
                if job == "delete" && point == "temp" {
                    continue; // it has no such step
                }
                let f = Fixture::new(&format!("swap-{job}-{point}-{replaced}"));
                let mut log = f.open();
                let task = log.begin("chat-1");
                let approved = file_id(&f.a, "a.txt").unwrap();
                std::thread::sleep(std::time::Duration::from_millis(20)); // so the edit has a later date
                let (file, other) = (f.ws.join("a.txt"), f.base.join("other"));
                disk::when(point, move || {
                    // As long as before.
                    if replaced {
                        fs::write(&other, "X").unwrap();
                        fs::rename(&other, &file).unwrap();
                    } else {
                        fs::write(&file, "X").unwrap();
                    }
                });
                let r = match job {
                    "write" => log.write(&f.a, "a.txt", "new", approved.as_deref()),
                    _ => log.delete(&f.a, "a.txt", approved.as_deref()),
                };
                let at = format!("{job} at {point}, replaced: {replaced}");
                assert!(f.ws.join("a.txt").exists(), "{at}");
                assert_eq!((f.read("a.txt").as_str(), r.map_err(|e| e.code)), ("X", Err("CHANGED")), "{at}");
                assert_eq!((f.files().len(), f.backups().len()), (2, 0), "{at}");
                assert_eq!(log.undo(&f.a, task).restored, 0, "{at}");
            }
        }
    }
}

#[test]
fn a_file_that_appears_where_none_was_is_not_replaced_without_asking() {
    for point in ["approved", "planned", "temp"] {
        let f = Fixture::new(&format!("appears-{point}"));
        let mut log = f.open();
        log.begin("chat-1");
        let file = f.ws.join("new.txt");
        disk::when(point, move || fs::write(file, "mine").unwrap());
        let r = log.write(&f.a, "new.txt", "N", None);
        assert_eq!((f.read("new.txt").as_str(), r.map_err(|e| e.code)), ("mine", Err("CHANGED")), "{point}");
    }
}

// What the user and the model are told about each file has to match the disk.
#[test]
fn an_undo_says_where_each_file_is_now() {
    let f = Fixture::new("where");
    let list = |p: &str| crate::fs_tools::list_dir(&f.a, p).unwrap();
    let told = |r: &Undone| {
        let v = serde_json::to_value(r).unwrap();
        let place = |p: &serde_json::Value| p.as_str().map(|p| p.strip_prefix(f.ws.to_str().unwrap()).unwrap()[1..].to_string());
        let files = |key: &str| -> Vec<_> {
            v[key].as_array().into_iter().flatten().map(|b| (b["path"].as_str().unwrap().to_string(), place(&b["now"]))).collect()
        };
        (files("back"), files("failed"))
    };
    let at = |path: &str, now: Option<&str>| (path.to_string(), now.map(String::from));
    fs::create_dir(f.ws.join("试试")).unwrap();
    for name in ["一", "二", "三"] {
        fs::write(f.ws.join(format!("试试/{name}.txt")), name).unwrap();
    }
    let mut log = f.open();
    let task = log.begin("chat-1");
    log.move_file(&f.a, "试试/一.txt", "试试/归档/一.txt").unwrap();
    log.move_file(&f.a, "试试/二.txt", "试试/归档/二.txt").unwrap();
    fs::write(f.ws.join("试试/一.txt"), "占位").unwrap();
    let r = log.undo(&f.a, task);
    assert_eq!((r.restored, r.failed[0].code), (1, "ALREADY_EXISTS"));
    assert_eq!((list("试试"), list("试试/归档")), ("一.txt\n三.txt\n二.txt\n归档/".into(), "一.txt".into()));
    assert_eq!(told(&r), (vec![at("试试/归档/二.txt", Some("试试/二.txt"))], vec![at("试试/归档/一.txt", Some("试试/归档/一.txt"))]));

    // Several steps on one file count as one, and it is where the last of them put it.
    let task = log.begin("chat-1");
    log.move_file(&f.a, "a.txt", "docs/a.txt").unwrap();
    log.put(&f.a, "docs/a.txt", "second").unwrap();
    log.move_file(&f.a, "docs", "papers").unwrap();
    log.put(&f.a, "new.txt", "N").unwrap();
    log.move_file(&f.a, "new.txt", "papers/new.txt").unwrap();
    log.remove(&f.a, "b.txt").unwrap();
    let r = log.undo(&f.a, task);
    assert_eq!(r.restored, 6);
    assert_eq!(
        told(&r),
        (vec![at("b.txt", Some("b.txt")), at("papers/new.txt", None), at("papers", Some("docs")), at("docs/a.txt", Some("a.txt"))], vec![])
    );
}

fn codes(r: &Undone) -> Vec<&str> {
    r.failed.iter().map(|f| f.code).collect()
}

// Also when the disk gives the new file the number of the old one, as Linux disks often do.
#[test]
fn a_file_the_user_made_with_the_same_contents_is_not_undone() {
    for (path, moved_away) in [("new.txt", false), ("new.txt", true), ("a.txt", false), ("a.txt", true)] {
        let f = Fixture::new(&format!("same-contents-{path}-{moved_away}"));
        let mut log = f.open();
        let task = log.begin("c");
        log.put(&f.a, path, "N").unwrap();
        if moved_away {
            fs::rename(f.ws.join(path), f.base.join("elsewhere")).unwrap();
        } else {
            fs::remove_file(f.ws.join(path)).unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(f.ws.join(path), "N").unwrap();
        let theirs = file_id(&f.a, path).unwrap();
        let r = log.undo(&f.a, task);
        assert_eq!((r.restored, codes(&r)), (0, vec!["NOT_OURS"]), "{path} {moved_away}");
        assert_eq!(file_id(&f.a, path).unwrap(), theirs);
        // Still so after a restart, and the old version isn't lost.
        drop(log);
        assert_eq!(codes(&f.undo_last()), ["NOT_OURS"]);
        assert_eq!(f.backups().len(), usize::from(path == "a.txt"));
    }
}

#[test]
fn a_log_that_does_not_say_which_file_was_written_leaves_it_alone() {
    for path in ["new.txt", "a.txt"] {
        let f = Fixture::new(&format!("older-write-{path}"));
        let mut log = f.open();
        log.begin("c");
        log.put(&f.a, path, "N").unwrap();
        drop(log);
        let file = f.base.join("data/undo.jsonl");
        let lines = fs::read_to_string(&file).unwrap();
        let older: Vec<String> = lines
            .lines()
            .map(|l| match serde_json::from_str::<serde_json::Value>(l) {
                Ok(mut v) => {
                    if let Some(w) = v.pointer_mut("/Item/change/Written").and_then(|w| w.as_object_mut()) {
                        w.remove("new");
                    }
                    v.to_string()
                }
                Err(_) => l.into(),
            })
            .collect();
        fs::write(&file, older.join("\n")).unwrap();
        assert_eq!(codes(&f.undo_last()), ["NO_RECORD"], "{path}");
        assert_eq!(f.read(path), "N");
        assert_eq!(f.backups().len(), usize::from(path == "a.txt"));
    }
}

// Without hard links the old version comes back as a copy, which earlier steps have to know.
#[test]
fn several_writes_to_one_file_can_all_be_undone() {
    for lacks in [0, 1] {
        let f = Fixture::new(&format!("writes-{lacks}"));
        let before = f.files();
        disk::lacks(lacks);
        let mut log = f.open();
        let task = log.begin("c");
        log.put(&f.a, "new.txt", "1").unwrap();
        log.put(&f.a, "new.txt", "2").unwrap();
        log.move_file(&f.a, "new.txt", "docs/new.txt").unwrap();
        log.put(&f.a, "docs/new.txt", "3").unwrap();
        log.remove(&f.a, "docs/new.txt").unwrap();
        let r = log.undo(&f.a, task);
        disk::lacks(0);
        assert_eq!((r.restored, failed(&r)), (5, vec![]), "{lacks}");
        assert_eq!(f.files(), before);
    }
}

#[test]
fn a_written_file_saved_again_in_place_can_still_be_undone() {
    let f = Fixture::new("in-place");
    let before = f.files();
    let mut log = f.open();
    let task = log.begin("c");
    log.put(&f.a, "new.txt", "N").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(f.ws.join("new.txt"), "N").unwrap();
    assert_eq!(log.undo(&f.a, task).restored, 1);
    assert_eq!(f.files(), before);
}
