use super::*;
use crate::access::Folder;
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
        let out = child(&self.base, job).env("CRASH_AT", point).output().unwrap();
        assert!(!out.status.success(), "{job} never got to {point}");
    }
    fn undo_last(&self) -> Undone {
        let mut log = self.open();
        let last = log.last().expect("nothing to undo");
        log.undo(&self.a, last.task)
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
        "new" => log.write(a, "n/new.txt", "N").unwrap(),
        "replace" => log.write(a, "a.txt", "second").unwrap(),
        "delete" => log.delete(a, "a.txt").unwrap(),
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
            log.write(&a, &format!("keep/{i}.txt"), "changed").unwrap();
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
        log.write(&f.a, "a.txt", "second").unwrap();
        log.write(&f.a, "a.txt", "third").unwrap();
        log.delete(&f.a, "b.txt").unwrap();
        log.move_file(&f.a, "a.txt", "b.txt").unwrap();
        log.write(&f.a, "new/n.txt", "N").unwrap();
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
        ("new", &["planned", "temp", "linked", "performed"][..]),
        ("replace", &["planned", "temp", "backed-up", "trashed", "linked", "performed"]),
        ("delete", &["planned", "backed-up", "trashed", "performed"]),
        ("move", &["planned", "folders", "performed"]),
    ] {
        for point in points {
            let f = Fixture::new(&format!("kill-{job}-{point}"));
            let before = f.tree();
            f.crash(job, point);
            let r = f.undo_last();
            assert_eq!((r.failed, r.unsure), (vec![], vec![]), "{job} at {point}");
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
            assert_eq!((r.failed, r.unsure), (vec![], vec![]), "{job} at {point}");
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
        assert_eq!((r.failed, r.unsure), (vec![], vec![]), "round {round}");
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
        assert_eq!((r.restored, r.unsure, r.failed), (1, vec![path.to_string()], vec![]), "{job} at {point}");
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
        log.write(&f.a, "k.txt", "new").unwrap();
    }
    // As if killed before the last step was noted as done, and edited before the restart.
    let file = f.base.join("data/undo.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    fs::write(&file, lines[..lines.len() - 1].join("\n")).unwrap();
    fs::write(f.ws.join("k.txt"), "mine").unwrap();
    let r = f.undo_last();
    assert_eq!((r.restored, r.failed, r.unsure), (1, vec![], vec!["k.txt".to_string()]));
    assert_eq!((f.read("k.txt"), f.read("b.txt")), ("mine".into(), "B".into()));
    assert!(!f.ws.join("a.txt").exists());
}

#[test]
fn never_overwrites_what_the_user_did_after_the_restart() {
    let f = Fixture::new("edited");
    {
        let mut log = f.open();
        log.begin("chat-1");
        log.delete(&f.a, "a.txt").unwrap();
        log.write(&f.a, "b.txt", "draft").unwrap();
    }
    let mut log = f.open();
    fs::write(f.ws.join("a.txt"), "mine").unwrap();
    fs::write(f.ws.join("b.txt"), "draft, edited").unwrap();
    let task = log.last().unwrap().task;
    let r = log.undo(&f.a, task);
    assert_eq!((r.restored, r.failed), (0, vec!["b.txt".to_string(), "a.txt".to_string()]));
    assert_eq!((f.read("a.txt"), f.read("b.txt")), ("mine".into(), "draft, edited".into()));
}

#[test]
fn a_restart_keeps_only_the_last_task_that_changed_something() {
    let f = Fixture::new("last");
    {
        let mut log = f.open();
        let first = log.begin("chat-1");
        log.delete(&f.a, "a.txt").unwrap();
        let second = log.begin("chat-2");
        log.delete(&f.a, "b.txt").unwrap();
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
    log.delete(&f.a, "b.txt").unwrap();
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
    log.write(&f.a, "c.txt", "new").unwrap();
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
        log.delete(&f.a, "a.txt").unwrap();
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
    assert_eq!(log.delete(&f.a, "a.txt").unwrap_err().code, "LOG_FAILED");
    assert_eq!(f.read("a.txt"), "A");
}
