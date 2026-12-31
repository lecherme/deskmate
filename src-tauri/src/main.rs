// On Windows, don't open a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod access;
mod chats;
mod documents;
mod file_kind;
mod fs_tools;
mod trash;
mod undo_log;
#[cfg(feature = "window-test")]
mod window_test;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use access::{can_share, Access, Folder};
use fs_tools::{ToolError, ToolResult};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use undo_log::{Last, Log, Undone};

// What the agent may touch. Only the commands below change it, and granting anything
// takes a click in a system dialog, so neither the model nor the webview can do it alone.
struct Shared(Mutex<Access>);

impl Shared {
    fn get(&self) -> Access {
        self.0.lock().unwrap().clone()
    }
}

// Every change the agent makes to files, so the user can undo it, also after a restart.
struct Changes(Mutex<Log>);

// The key in use. Starts from initial_key(); set_key() replaces it.
struct ApiKey(Mutex<Option<String>>);

// Where packaged builds remember the key: the system's own password store.
// Dev builds stay out of it, because macOS would ask for permission again after every rebuild.
fn keychain() -> keyring::Result<keyring::Entry> {
    keyring::Entry::new("io.github.lecherme.deskmate", "MINIMAX_API_KEY")
}

// Packaged builds: the remembered key, else MINIMAX_API_KEY from the environment.
// Dev builds: the environment, else .env.local in the repo root.
fn initial_key() -> Option<String> {
    let from_env = std::env::var("MINIMAX_API_KEY").ok().filter(|k| !k.is_empty());
    if !cfg!(debug_assertions) {
        return keychain().and_then(|k| k.get_password()).ok().or(from_env);
    }
    if from_env.is_some() {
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
fn list_dir(shared: State<Shared>, path: Option<String>) -> ToolResult {
    fs_tools::list_dir(&shared.get(), path.as_deref().unwrap_or("."))
}

#[tauri::command(async)]
fn read_file(shared: State<Shared>, path: String, offset: Option<usize>) -> ToolResult {
    fs_tools::read_file(&shared.get(), &path, offset)
}

#[tauri::command(async)]
fn read_pdf(shared: State<Shared>, path: String) -> Result<tauri::ipc::Response, ToolError> {
    fs_tools::read_pdf(&shared.get(), &path).map(tauri::ipc::Response::new)
}

#[tauri::command(async)]
fn write_file(shared: State<Shared>, log: State<Changes>, path: String, content: String, approved: Option<String>) -> ToolResult {
    log.0.lock().unwrap().write(&shared.get(), &path, &content, approved.as_deref())?;
    Ok(format!("Wrote {} chars to {path}", content.chars().count()))
}

#[tauri::command(async)]
fn move_file(shared: State<Shared>, log: State<Changes>, from: String, to: String) -> ToolResult {
    log.0.lock().unwrap().move_file(&shared.get(), &from, &to)?;
    Ok(format!("Moved {from} -> {to}"))
}

// Called when the user sends something. Changes from now on belong to this task.
#[tauri::command(async)]
fn begin_task(log: State<Changes>, chat: String) -> u64 {
    log.0.lock().unwrap().begin(&chat)
}

// For the undo buttons after a restart: the newest task that can be undone, after older ones whose undo failed.
#[tauri::command(async)]
fn undo_offers(log: State<Changes>) -> Vec<Last> {
    log.0.lock().unwrap().offers()
}

#[tauri::command(async)]
fn give_up_undo(log: State<Changes>, task: u64) {
    log.0.lock().unwrap().give_up(task)
}

// For the user's undo button; the model has no tool for it.
#[tauri::command(async)]
fn undo_task(shared: State<Shared>, log: State<Changes>, task: u64) -> Undone {
    log.0.lock().unwrap().undo(&shared.get(), task)
}

#[tauri::command(async)]
fn delete_file(shared: State<Shared>, log: State<Changes>, path: String, approved: Option<String>) -> ToolResult {
    log.0.lock().unwrap().delete(&shared.get(), &path, approved.as_deref())?;
    Ok(format!("Moved {path} to the Trash"))
}

#[tauri::command(async)]
fn file_id(shared: State<Shared>, path: String) -> Result<Option<String>, ToolError> {
    fs_tools::file_id(&shared.get(), &path)
}

#[derive(Serialize)]
struct FolderInfo {
    path: PathBuf,
    name: String,
    writable: bool,
}

#[tauri::command]
fn list_folders(shared: State<Shared>) -> Vec<FolderInfo> {
    let folders = shared.get().folders.into_iter();
    folders
        .map(|f| FolderInfo {
            name: f.path.file_name().unwrap_or(f.path.as_os_str()).to_string_lossy().into_owned(),
            path: f.path,
            writable: f.writable,
        })
        .collect()
}

fn folders_file(app: &AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().app_config_dir()?.join("folders.json"))
}

// Remembers the shared folders, without the workspace, for the next start.
fn save_folders(app: &AppHandle, access: &Access) -> Result<(), String> {
    let file = folders_file(app).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&access.folders[1..]).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(file.parent().unwrap()).and_then(|_| std::fs::write(file, json)).map_err(|e| e.to_string())
}

fn load_folders(app: &AppHandle, home: &std::path::Path) -> Vec<Folder> {
    let text = folders_file(app).ok().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    let mut folders: Vec<Folder> = serde_json::from_str(&text).unwrap_or_default();
    // A folder may have been deleted or replaced by a link since it was shared.
    folders.retain(|f| f.path.canonicalize().is_ok_and(|p| p == f.path) && can_share(home, &f.path).is_ok());
    folders
}

// Opens the system folder picker. New folders start read-only.
#[tauri::command(async)]
fn add_folder(app: AppHandle, window: tauri::WebviewWindow, shared: State<Shared>) -> Result<(), String> {
    let picked = app.dialog().file().set_parent(&window).set_title("选择要给 deskmate 看的文件夹").blocking_pick_folder();
    let Some(picked) = picked else { return Ok(()) };
    let path = picked.into_path().map_err(|e| e.to_string())?.canonicalize().map_err(|e| e.to_string())?;
    let mut access = shared.0.lock().unwrap();
    can_share(&access.home, &path)?;
    if access.folders.iter().all(|f| f.path != path) {
        access.folders.push(Folder { path, writable: false });
        save_folders(&app, &access)?;
    }
    Ok(())
}

#[tauri::command(async)]
fn set_folder_writable(
    app: AppHandle,
    window: tauri::WebviewWindow,
    shared: State<Shared>,
    path: PathBuf,
    writable: bool,
) -> Result<(), String> {
    if writable {
        let text = format!("{}\n\n移动和新建文件会直接进行，删除和覆盖仍会先问你。", path.display());
        let buttons = MessageDialogButtons::OkCancelCustom("允许修改".into(), "取消".into());
        let ok = app.dialog().message(text).title("允许 deskmate 修改这个文件夹？").buttons(buttons).parent(&window).blocking_show();
        if !ok {
            return Ok(());
        }
    }
    let mut access = shared.0.lock().unwrap();
    if let Some(f) = access.folders.iter_mut().skip(1).find(|f| f.path == path) {
        f.writable = writable;
        save_folders(&app, &access)?;
    }
    Ok(())
}

#[tauri::command(async)]
fn remove_folder(app: AppHandle, shared: State<Shared>, path: PathBuf) -> Result<(), String> {
    let mut access = shared.0.lock().unwrap();
    let mut index = 0;
    access.folders.retain(|f| {
        index += 1;
        index == 1 || f.path != path
    });
    save_folders(&app, &access)
}

fn chats_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("chats"))
}

#[tauri::command(async)]
fn list_chats(app: AppHandle) -> Result<Vec<chats::ChatInfo>, String> {
    Ok(chats::list(&chats_dir(&app)?))
}

#[tauri::command(async)]
fn read_chat(app: AppHandle, id: String) -> Result<Vec<Value>, String> {
    chats::read(&chats_dir(&app)?, &id)
}

#[tauri::command(async)]
fn append_chat(app: AppHandle, id: String, record: Value) -> Result<(), String> {
    chats::append(&chats_dir(&app)?, &id, &record)
}

#[tauri::command(async)]
fn delete_chat(app: AppHandle, id: String) -> Result<(), String> {
    chats::delete(&chats_dir(&app)?, &id)
}

#[tauri::command]
fn has_key(state: State<ApiKey>) -> bool {
    state.0.lock().unwrap().is_some()
}

// Uses the key from now on and says whether it is remembered for the next start.
// An error means only the remembering failed.
#[tauri::command(async)]
fn set_key(state: State<ApiKey>, key: String) -> Result<bool, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("the key is empty".into());
    }
    *state.0.lock().unwrap() = Some(key.to_string());
    if cfg!(debug_assertions) {
        return Ok(false);
    }
    keychain().and_then(|k| k.set_password(key)).map(|_| true).map_err(|e| e.to_string())
}

// Wakes the running request, if any, so that stopping also closes the connection.
struct Cancel(tokio::sync::Notify);

#[tauri::command]
fn cancel_request(cancel: State<Cancel>) {
    cancel.0.notify_waiters();
}

// Sends one Messages API request. It is made here, not in the webview:
// the UI can set the key but not read it back.
#[tauri::command]
async fn complete(state: State<'_, ApiKey>, cancel: State<'_, Cancel>, body: Value) -> Result<Value, String> {
    let key = state.0.lock().unwrap().clone().ok_or("API key is not set")?;
    tokio::select! {
        result = post(key, body) => result,
        _ = cancel.0.notified() => Err("stopped".into()),
    }
}

#[cfg(not(feature = "window-test"))]
fn model_url() -> String {
    "https://api.minimaxi.com/anthropic/v1/messages".into()
}
#[cfg(feature = "window-test")]
use window_test::model_url;

async fn post(key: String, body: Value) -> Result<Value, String> {
    let res = reqwest::Client::new()
        .post(model_url())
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
    let builder = tauri::Builder::default();
    #[cfg(feature = "window-test")]
    let builder = window_test::drive(builder);
    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let home = app.path().home_dir()?.canonicalize()?;
            let workspace = home.join(".deskmate").join("workspace");
            std::fs::create_dir_all(&workspace)?;
            let mut folders = vec![Folder { path: workspace.canonicalize()?, writable: true }];
            folders.extend(load_folders(app.handle(), &home));
            app.manage(Shared(Mutex::new(Access { home, folders })));
            app.manage(Changes(Mutex::new(Log::open(&app.path().app_data_dir()?))));
            Ok(())
        })
        .manage(Cancel(tokio::sync::Notify::new()))
        .manage(ApiKey(Mutex::new(initial_key())))
        .invoke_handler(tauri::generate_handler![
            list_dir, read_file, read_pdf, write_file, move_file, begin_task, undo_offers, give_up_undo, undo_task, delete_file, file_id,
            list_folders, add_folder, set_folder_writable, remove_folder,
            list_chats, read_chat, append_chat, delete_chat, has_key, set_key, complete, cancel_request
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
