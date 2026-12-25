// Moves one file to the system trash, where the user can still find it.
use std::path::Path;

// Tests delete for real, so they don't fill the developer's own trash.
#[cfg(test)]
pub fn to_trash(file: &Path) -> Result<(), String> {
    std::fs::remove_file(file).map_err(|e| e.to_string())
}

#[cfg(all(not(test), target_os = "macos"))]
pub fn to_trash(file: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let path = file.to_str().ok_or("the file name is not valid text")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).map_err(|e| e.to_string())
}

// Linux is only used for development.
#[cfg(all(not(test), target_os = "linux"))]
pub fn to_trash(file: &Path) -> Result<(), String> {
    let out = std::process::Command::new("gio").args(["trash", "--"]).arg(file).output().map_err(|e| e.to_string())?;
    out.status.success().then_some(()).ok_or_else(|| String::from_utf8_lossy(&out.stderr).into_owned())
}

#[cfg(all(not(test), windows))]
pub fn to_trash(_: &Path) -> Result<(), String> {
    Err("the Recycle Bin is not supported yet".into())
}
