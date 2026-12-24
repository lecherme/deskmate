// On Windows, don't open a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::Manager;

// Real path of an existing file or folder, refusing anything outside the workspace.
// canonicalize follows symlinks, and Path::starts_with compares whole components,
// so "/ws-private" is not inside "/ws".
fn existing_in_workspace(root: &Path, path: &str) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let target = root.join(path).canonicalize().map_err(|_| format!("NOT_FOUND: {path}"))?;
    if target.starts_with(&root) {
        Ok(target)
    } else {
        Err(format!("OUTSIDE_WORKSPACE: {path}"))
    }
}

fn list_dir_in(root: &Path, path: &str) -> Result<String, String> {
    let dir = existing_in_workspace(root, path)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let mut name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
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

#[tauri::command]
fn list_dir(app: tauri::AppHandle, path: String) -> Result<String, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let root = home.join(".deskmate").join("workspace");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    list_dir_in(&root, &path)
}

// Held in memory only: gone when the app closes. Starts from MINIMAX_API_KEY if set.
struct ApiKey(Mutex<Option<String>>);

#[tauri::command]
fn has_key(state: tauri::State<ApiKey>) -> bool {
    state.0.lock().unwrap().is_some()
}

#[tauri::command]
fn set_key(state: tauri::State<ApiKey>, key: String) {
    let key = key.trim();
    *state.0.lock().unwrap() = (!key.is_empty()).then(|| key.to_string());
}

// The request is made here, not in the webview. The UI can set the key but not read it back.
#[tauri::command]
async fn ask_model(state: tauri::State<'_, ApiKey>, prompt: String) -> Result<String, String> {
    let key = state.0.lock().unwrap().clone().ok_or("API key is not set")?;
    let res = reqwest::Client::new()
        .post("https://api.minimaxi.com/anthropic/v1/messages")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(&json!({
            "model": "MiniMax-M3",
            "max_tokens": 2048,
            "messages": [{ "role": "user", "content": prompt }],
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status();
    let body: Value = res.json().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("{status}: {body}"));
    }
    let blocks = body["content"].as_array().ok_or("unexpected response")?;
    Ok(blocks.iter().filter_map(|b| b["text"].as_str()).collect())
}

fn main() {
    tauri::Builder::default()
        .manage(ApiKey(Mutex::new(std::env::var("MINIMAX_API_KEY").ok())))
        .invoke_handler(tauri::generate_handler![list_dir, has_key, set_key, ask_model])
        .run(tauri::generate_context!())
        .expect("failed to start deskmate");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_inside_and_refuses_outside() {
        let base = std::env::temp_dir().join(format!("deskmate-rs-{}", std::process::id()));
        let root = base.join("ws");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::create_dir_all(base.join("ws-private")).unwrap();
        fs::write(root.join("a.txt"), "hi").unwrap();

        assert_eq!(list_dir_in(&root, ".").unwrap(), "a.txt\ndocs/");
        assert_eq!(list_dir_in(&root, "docs").unwrap(), "(empty)");
        for outside in ["..", "../ws-private"] {
            assert!(list_dir_in(&root, outside).unwrap_err().starts_with("OUTSIDE_WORKSPACE"));
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&base, root.join("link")).unwrap();
            assert!(list_dir_in(&root, "link").unwrap_err().starts_with("OUTSIDE_WORKSPACE"));
        }
        fs::remove_dir_all(&base).unwrap();
    }
}
