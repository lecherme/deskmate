// Which folders the agent may touch. Every file tool resolves its paths here.
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fs_tools::{err, present, ToolError};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Folder {
    // Real path, with links already resolved.
    pub path: PathBuf,
    pub writable: bool,
}

#[derive(Clone)]
pub struct Access {
    pub home: PathBuf,
    // The first folder is the workspace; relative paths start there.
    pub folders: Vec<Folder>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Need {
    Read,
    Write,
}

fn hidden(p: &Path) -> bool {
    p.components().any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with('.')))
}

impl Access {
    // Turns a path from the model into a real one, or refuses it.
    pub fn resolve(&self, path: &str, need: Need) -> Result<PathBuf, ToolError> {
        let joined = match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => self.folders[0].path.join(path),
        };
        // Collapse "." and ".." without touching the disk.
        let mut target = PathBuf::new();
        for part in joined.components() {
            match part {
                Component::ParentDir => {
                    target.pop();
                }
                Component::CurDir => {}
                other => target.push(other),
            }
        }
        self.check(&target, path, need)?;

        // The target may not exist yet, so check where its deepest existing ancestor really is.
        for ancestor in target.ancestors() {
            if let Ok(real) = ancestor.canonicalize() {
                self.check(&real, path, need)?;
                return Ok(target);
            }
            if present(ancestor) {
                return Err(err("NOT_ALLOWED", format!("{path} goes through a broken link"), "Use a different path."));
            }
        }
        Err(self.outside(path))
    }

    fn outside(&self, path: &str) -> ToolError {
        err(
            "NOT_ALLOWED",
            format!("{path} is not in a folder the user has shared"),
            "Tell the user you can't access it and that they can share a folder with the 添加文件夹 button. Don't retry.",
        )
    }

    // `real` must be in a shared folder, not hidden, and writable if needed.
    // With nested shared folders, the innermost one decides.
    fn check(&self, real: &Path, shown: &str, need: Need) -> Result<(), ToolError> {
        // starts_with compares whole components, so "/ws-private" is not inside "/ws".
        let folder = self
            .folders
            .iter()
            .filter(|f| real.starts_with(&f.path))
            .max_by_key(|f| f.path.components().count())
            .ok_or_else(|| self.outside(shown))?;
        if real.strip_prefix(&folder.path).is_ok_and(hidden) {
            return Err(err(
                "HIDDEN",
                format!("Names starting with \".\" are never opened, whether or not they exist: {shown}"),
                "They often hold passwords. Tell the user you don't open them, and don't suggest a way around it.",
            ));
        }
        if need == Need::Write && !folder.writable {
            return Err(err(
                "READ_ONLY",
                format!("{shown} is in a folder shared as read-only"),
                "Tell the user to open 能看到 at the bottom of the window and click 允许修改 if they want this. Don't retry.",
            ));
        }
        Ok(())
    }

    // Is this one of the shared folders, or does it contain one?
    pub fn holds_shared_folder(&self, p: &Path) -> bool {
        self.folders.iter().any(|f| f.path.starts_with(p))
    }
}

// May the user share this folder? `path` must be a real path. The error is shown to the user.
pub fn can_share(home: &Path, path: &Path) -> Result<(), &'static str> {
    if home.starts_with(path) {
        return Err("范围太大了，请选里面具体的文件夹，比如桌面或下载。");
    }
    if let Ok(rest) = path.strip_prefix(home) {
        let system = rest.starts_with("Library") || rest.starts_with("AppData");
        if system || hidden(rest) {
            return Err("这里存放着密码或系统设置，不能添加。");
        }
        return Ok(());
    }
    // Outside the home folder, only external drives.
    if ["/Volumes", "/media", "/mnt"].iter().any(|d| path != Path::new(d) && path.starts_with(d)) && !hidden(path) {
        return Ok(());
    }
    Err("这是系统目录，不能添加。")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decides_which_folders_can_be_shared() {
        let home = Path::new("/Users/me");
        for ok in ["/Users/me/Desktop", "/Users/me/Desktop/code", "/Volumes/usb"] {
            assert!(can_share(home, Path::new(ok)).is_ok(), "{ok}");
        }
        for bad in [
            "/", "/Users", "/Users/me", "/Users/me/.ssh", "/Users/me/.config/gh", "/Users/me/Desktop/.git",
            "/Users/me/Library/Keychains", "/Users/other/Desktop", "/etc", "/Volumes",
        ] {
            assert!(can_share(home, Path::new(bad)).is_err(), "{bad}");
        }
    }
}
