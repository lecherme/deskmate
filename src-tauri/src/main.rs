// On Windows, don't open a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod fs_tools;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use fs_tools::{Moved, ToolError, ToolResult};
use serde_json::Value;
use tauri::{Manager, State};

struct Workspace(PathBuf);

// Moves made since the app started, newest last.
struct MoveLog(Mutex<Vec<Moved>>);

// Held in memory only: gone when the app closes. Starts from initial_key().
struct ApiKey(Mutex<Option<String>>);

// MINIMAX_API_KEY from the environment or, in dev builds only, from .env.local in the repo root.
fn initial_key() -> Option<String> {
    let from_env = std::env::var("MINIMAX_API_KEY").ok().filter(|k| !k.is_empty());
    if from_env.is_some() || !cfg!(debug_assertions) {
        return from_env;
    }
    let file = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../.env.local")).ok()?;
    key_in(&file)
}

fn key_in(env_file: &str) -> Option<String> {
    let value = env_file.lines().find_map(|line| {
        let line = line.trim();
        let (name, value) = line.strip_prefix("export ").unwrap_or(line).split_once('=')?;
        (name.trim() == "MINIMAX_API_KEY").then_some(value)
    })?;
    let value = value.trim().trim_matches(['"', '\'']);
    (!value.is_empty()).then(|| value.to_string())
}

// The tool commands take the same argument names as the specs in src/tools/fs-specs.ts.
#[tauri::command(async)]
fn list_dir(ws: State<Workspace>, path: Option<String>) -> ToolResult {
    fs_tools::list_dir(&ws.0, path.as_deref().unwrap_or("."))
}

#[tauri::command(async)]
fn read_file(ws: State<Workspace>, path: String, offset: Option<usize>) -> ToolResult {
    fs_tools::read_file(&ws.0, &path, offset)
}

#[tauri::command(async)]
fn write_file(ws: State<Workspace>, path: String, content: String) -> ToolResult {
    fs_tools::write_file(&ws.0, &path, &content)
}

#[tauri::command(async)]
fn move_file(ws: State<Workspace>, log: State<MoveLog>, from: String, to: String) -> ToolResult {
    let moved = fs_tools::move_file(&ws.0, &from, &to)?;
    log.0.lock().unwrap().push(moved);
    Ok(format!("Moved {from} -> {to}"))
}

// Undoes the last `count` moves. For the user's undo button; the model has no tool for it.
#[tauri::command(async)]
fn undo_moves(ws: State<Workspace>, log: State<MoveLog>, count: usize) -> Vec<String> {
    let mut log = log.0.lock().unwrap();
    let start = log.len().saturating_sub(count);
    fs_tools::undo_moves(&ws.0, log.split_off(start))
}

#[tauri::command(async)]
fn delete_file(ws: State<Workspace>, path: String) -> ToolResult {
    fs_tools::delete_file(&ws.0, &path)
}

#[tauri::command(async)]
fn file_exists(ws: State<Workspace>, path: String) -> Result<bool, ToolError> {
    fs_tools::exists(&ws.0, &path)
}

#[tauri::command]
fn has_key(state: State<ApiKey>) -> bool {
    state.0.lock().unwrap().is_some()
}

#[tauri::command]
fn set_key(state: State<ApiKey>, key: String) {
    let key = key.trim();
    *state.0.lock().unwrap() = (!key.is_empty()).then(|| key.to_string());
}

// Sends one Messages API request. It is made here, not in the webview:
// the UI can set the key but not read it back.
#[tauri::command]
async fn complete(state: State<'_, ApiKey>, body: Value) -> Result<Value, String> {
    let key = state.0.lock().unwrap().clone().ok_or("API key is not set")?;
    let res = reqwest::Client::new()
        .post("https://api.minimaxi.com/anthropic/v1/messages")
        .timeout(Duration::from_secs(300))
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status();
    let text = res.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("{status}: {text}"));
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let root = app.path().home_dir()?.join(".deskmate").join("workspace");
            std::fs::create_dir_all(&root)?;
            app.manage(Workspace(root));
            Ok(())
        })
        .manage(MoveLog(Mutex::new(Vec::new())))
        .manage(ApiKey(Mutex::new(initial_key())))
        .invoke_handler(tauri::generate_handler![
            list_dir, read_file, write_file, move_file, undo_moves, delete_file, file_exists, has_key, set_key, complete
        ])
        .run(tauri::generate_context!())
        .expect("failed to start deskmate");
}

#[cfg(test)]
mod tests {
    use super::key_in;

    #[test]
    fn reads_key_from_env_file() {
        assert_eq!(key_in("# note\nOTHER=1\nMINIMAX_API_KEY=abc\n").as_deref(), Some("abc"));
        assert_eq!(key_in("export MINIMAX_API_KEY = \"abc\"").as_deref(), Some("abc"));
        assert_eq!(key_in("#MINIMAX_API_KEY=abc\nMINIMAX_API_KEY=\n"), None);
    }
}
