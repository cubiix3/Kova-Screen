//! IPC commands for the Settings and Recent Captures windows.
//!
//! # The key never crosses this boundary
//!
//! The vgy.me user key can be *written* from the UI and its presence can be
//! *queried*, but there is deliberately no command that reads it back. Once
//! saved it lives only in Credential Manager and is read directly by the upload
//! thread, so it never enters the WebView, a devtools console, or an IPC log.
//!
//! # Paths are validated, not trusted
//!
//! Anything from the UI that becomes a filesystem path is checked against the
//! history database first, so a crafted IPC call cannot make the app open or
//! delete an arbitrary file.

use std::path::PathBuf;
use std::sync::Arc;

use kova_history::{Entry, UploadState};
use kova_screen_core::settings::Settings;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::actions::{self, Action};
use crate::app::AppState;

/// IPC errors are plain strings: the frontend shows them verbatim, so they must
/// already read as user-facing text.
type CmdResult<T> = std::result::Result<T, String>;

fn describe(error: kova_screen_core::Error) -> String {
    error.to_string()
}

/// Runs file, database or image work off the main thread.
///
/// Tauri runs synchronous commands on the main thread, so a large image or a
/// slow network folder would freeze every window and the tray until it ended.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| format!("The background task failed: {err}"))?
}

/// Everything the settings window needs in one round trip.
#[derive(serde::Serialize)]
pub struct SettingsView {
    settings: Settings,
    /// Whether a vgy.me key is saved. Never the key itself.
    has_user_key: bool,
    /// Bindings that could not be registered, with a reason.
    hotkey_failures: Vec<HotkeyFailureView>,
    capture_dir: String,
    version: &'static str,
    /// True when the WebP encoder cannot honour the quality slider.
    webp_is_lossless: bool,
}

#[derive(serde::Serialize)]
pub struct HotkeyFailureView {
    action: String,
    binding: String,
    reason: String,
    taken_by_another_app: bool,
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<AppState>>) -> CmdResult<SettingsView> {
    let state = Arc::clone(state.inner());
    blocking(move || settings_view(&state)).await
}

fn settings_view(state: &AppState) -> CmdResult<SettingsView> {
    let settings = state.settings();
    Ok(SettingsView {
        capture_dir: settings
            .capture_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        settings,
        has_user_key: kova_platform::credentials::exists(kova_platform::credentials::VGY_TARGET),
        hotkey_failures: state
            .hotkey_failures()
            .into_iter()
            .map(|f| HotkeyFailureView {
                action: f.action,
                binding: f.binding,
                reason: f.reason,
                taken_by_another_app: f.taken_by_another_app,
            })
            .collect(),
        version: env!("CARGO_PKG_VERSION"),
        // Documented honestly rather than showing a slider that does nothing.
        webp_is_lossless: true,
    })
}

/// Saves settings and re-applies the side effects they control.
#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    settings: Settings,
) -> CmdResult<SettingsView> {
    // Reject a conflicting hotkey set before writing anything, so the user is
    // never left with a saved config that silently drops a binding.
    let conflicts = hotkey_conflicts(&settings.hotkeys);
    if let Some((a, b)) = conflicts.first() {
        return Err(format!(
            "{} and {} are bound to the same shortcut",
            humanise(a),
            humanise(b)
        ));
    }

    let previous = state.save_settings(settings.clone()).map_err(describe)?;

    if previous.general.theme != settings.general.theme {
        crate::windows::apply_theme(&app, settings.general.theme)
            .map_err(|err| format!("Settings saved, but the theme could not be applied: {err}"))?;
    }

    // Autostart is external state, so it is only touched when it changed.
    if previous.general.launch_with_windows != settings.general.launch_with_windows {
        match std::env::current_exe() {
            Ok(exe) => {
                if let Err(err) = kova_platform::autostart::set_enabled(
                    settings.general.launch_with_windows,
                    &exe,
                ) {
                    tracing::warn!(%err, "could not update autostart");
                    return Err(format!(
                        "Settings saved, but autostart could not be changed: {err}"
                    ));
                }
            }
            Err(err) => {
                return Err(format!(
                    "Settings saved, but autostart could not be changed: {err}"
                ));
            }
        }
    }

    // Re-register hotkeys so a changed binding takes effect immediately.
    if previous.hotkeys != settings.hotkeys {
        crate::hotkeys::reregister(&app, state.inner());
    }

    settings_view(state.inner())
}

/// Bindings that name the same shortcut once the platform parser has
/// normalised modifier order and key aliases.
fn hotkey_conflicts(
    hotkeys: &kova_screen_core::settings::HotkeySettings,
) -> Vec<(&'static str, &'static str)> {
    hotkeys.conflicts_by(|binding| {
        kova_platform::Hotkey::parse(binding)
            .ok()
            .map(kova_platform::Hotkey::to_binding)
    })
}

fn humanise(action: &str) -> String {
    match action {
        "region_screenshot" => "Region screenshot".into(),
        "fullscreen_screenshot" => "Fullscreen screenshot".into(),
        "window_screenshot" => "Window screenshot".into(),
        "all_monitors_screenshot" => "All displays screenshot".into(),
        "repeat_last_region" => "Repeat last region".into(),
        "record_mp4" => "Record MP4".into(),
        "record_gif" => "Record GIF".into(),
        "stop_recording" => "Stop recording".into(),
        other => other.replace('_', " "),
    }
}

/// Stores the vgy.me user key in Credential Manager.
///
/// An empty string clears it. There is no matching getter by design.
#[tauri::command]
pub fn set_user_key(key: String) -> CmdResult<bool> {
    kova_platform::credentials::store(kova_platform::credentials::VGY_TARGET, key.trim())
        .map_err(describe)?;
    Ok(kova_platform::credentials::exists(
        kova_platform::credentials::VGY_TARGET,
    ))
}

/// Reports what a "Test Connection" can honestly determine.
///
/// vgy.me exposes no endpoint that validates a key without uploading, and this
/// app will not upload a file the user did not ask for just to check a
/// credential. So this confirms the key is stored and says plainly that it is
/// verified on the next real upload.
#[tauri::command]
pub fn test_user_key() -> CmdResult<String> {
    if kova_platform::credentials::exists(kova_platform::credentials::VGY_TARGET) {
        Ok("Key saved. vgy.me has no endpoint to verify a key without uploading, so it is checked on your next upload.".into())
    } else {
        Ok("No key saved. Uploads will be anonymous.".into())
    }
}

/// Recent captures for the history window.
#[derive(serde::Serialize)]
pub struct HistoryEntryView {
    #[serde(flatten)]
    entry: Entry,
    local_exists: bool,
    can_delete_online: bool,
}

#[tauri::command]
pub async fn get_history(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> CmdResult<Vec<HistoryEntryView>> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let Some(history) = state.history() else {
            return Err(state
                .history_error()
                .unwrap_or("History is unavailable in this session.")
                .to_string());
        };
        let configured = state.settings().storage.history_limit;
        let cap = if configured == 0 {
            2000
        } else {
            configured.min(2000)
        };
        let entries = history
            .recent_page(limit.unwrap_or(cap).min(2000), offset.unwrap_or(0))
            .map_err(describe)?;
        let scope = app.asset_protocol_scope();
        Ok(entries
            .into_iter()
            .map(|entry| {
                let local_exists = entry.path.is_file();
                if local_exists
                    && matches!(
                        entry.kind,
                        kova_history::CaptureKind::Screenshot | kova_history::CaptureKind::Gif
                    )
                    && !scope.is_allowed(&entry.path)
                    && let Err(err) = scope.allow_file(&entry.path)
                {
                    tracing::warn!(%err, "could not allow a capture thumbnail");
                }
                HistoryEntryView {
                    local_exists,
                    can_delete_online: entry.delete_url.is_some(),
                    entry,
                }
            })
            .collect())
    })
    .await
}

/// Looks a capture up by id, which is the only way this module accepts a path.
fn entry_of(state: &AppState, id: i64) -> CmdResult<Entry> {
    let history = state
        .history()
        .ok_or_else(|| "History is unavailable in this session.".to_string())?;
    history
        .get(id)
        .map_err(describe)?
        .ok_or_else(|| "That capture is no longer in the history.".to_string())
}

#[tauri::command]
pub async fn open_capture(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        if !entry.path.exists() {
            return Err("That file no longer exists.".into());
        }
        app.opener()
            .open_path(entry.path.to_string_lossy().to_string(), None::<&str>)
            .map_err(|e| e.to_string())
    })
    .await
}

/// Opens Explorer with the capture selected, not merely its folder.
#[tauri::command]
pub async fn reveal_capture(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        reveal_in_explorer(&entry.path)
    })
    .await
}

fn reveal_in_explorer(path: &std::path::Path) -> CmdResult<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut command = std::process::Command::new("explorer.exe");
    command.raw_arg(format!("/select,\"{}\"", path.to_string_lossy()));
    command.creation_flags(CREATE_NO_WINDOW);
    command
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open Explorer: {e}"))
}

#[tauri::command]
pub async fn open_capture_folder(app: AppHandle, state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || crate::windows::reveal_capture_folder(&app, &state).map_err(|e| e.to_string()))
        .await
}

#[tauri::command]
pub async fn copy_capture_file(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        if !entry.path.exists() {
            return Err("That file no longer exists.".into());
        }
        kova_platform::clipboard::set_file(&entry.path).map_err(describe)
    })
    .await
}

/// Puts a saved screenshot on the clipboard as an image.
#[tauri::command]
pub async fn copy_capture_image(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let (bitmap, png) = screenshot_image(&state, id)?;
        kova_platform::clipboard::set_image(&bitmap, &png).map_err(describe)
    })
    .await
}

#[tauri::command]
pub async fn pin_capture(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let (bitmap, png) = screenshot_image(&state, id)?;
        kova_platform::pin::show(bitmap, png).map_err(describe)
    })
    .await
}

fn screenshot_image(state: &AppState, id: i64) -> CmdResult<(kova_screen_core::Bitmap, Vec<u8>)> {
    let entry = entry_of(state, id)?;
    if entry.kind != kova_history::CaptureKind::Screenshot {
        return Err("Only screenshots can be pinned or copied as images. Copy the file for a GIF or a recording.".into());
    }
    if !entry.path.is_file() {
        return Err("That file no longer exists.".into());
    }
    let bitmap = kova_encode::still::decode_file(&entry.path).map_err(describe)?;
    let png = kova_encode::still::encode_still(
        &bitmap,
        kova_screen_core::settings::ImageFormat::Png,
        100,
    )
    .map_err(describe)?;
    Ok((bitmap, png))
}

#[tauri::command]
pub async fn copy_capture_path(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        kova_platform::clipboard::set_text(&entry.path.to_string_lossy()).map_err(describe)
    })
    .await
}

#[tauri::command]
pub async fn copy_capture_url(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        let settings = state.settings();

        let url = match settings.upload.url_kind {
            kova_screen_core::settings::UrlKind::DirectImage => {
                entry.direct_url.clone().or(entry.page_url.clone())
            }
            kova_screen_core::settings::UrlKind::PageUrl => {
                entry.page_url.clone().or(entry.direct_url.clone())
            }
        }
        .ok_or_else(|| "That capture has not been uploaded.".to_string())?;

        kova_platform::clipboard::set_text(&url).map_err(describe)
    })
    .await
}

/// Keeps network I/O off the UI event loop while the frontend awaits the result.
#[tauri::command]
pub async fn upload_capture(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<String> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        let kind = kova_upload::MediaKind::from_path(&entry.path)
            .ok_or_else(|| "That file type cannot be uploaded.".to_string())?;

        let settings = state.settings();
        let result =
            crate::upload::run(&state, entry.path.clone(), kind, Some(id)).map_err(describe)?;

        Ok(result.url_for(settings.upload.url_kind).to_string())
    })
    .await
}

/// Deletes the local file and forgets the row.
#[tauri::command]
pub async fn delete_capture_file(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;

        if entry.upload_state == UploadState::Uploading {
            return Err("Wait for the upload to finish before deleting this file.".into());
        }

        // A file that is already gone is the desired end state, not an error.
        if entry.path.exists() {
            std::fs::remove_file(&entry.path)
                .map_err(|e| format!("Could not delete the file: {e}"))?;
        }
        if let Some(history) = state.history()
            && entry.upload_state != UploadState::Uploaded
        {
            history.remove(id).map_err(describe)?;
        }
        state.notify_history_changed();
        Ok(())
    })
    .await
}

/// Forgets a capture whose local file is already gone.
#[tauri::command]
pub async fn forget_capture(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        if entry.path.exists() {
            return Err("Delete the local file before forgetting this capture.".into());
        }
        if entry.upload_state == UploadState::Uploading {
            return Err("Wait for the upload to finish before forgetting this capture.".into());
        }
        if let Some(history) = state.history() {
            history.remove(id).map_err(describe)?;
        }
        state.notify_history_changed();
        Ok(())
    })
    .await
}

/// Opens the project's release page. The address is fixed so this cannot be
/// turned into a general "open any URL" command.
#[tauri::command]
pub fn open_releases(app: AppHandle) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(
            "https://github.com/cubiix3/Kova-Screen/releases",
            None::<&str>,
        )
        .map_err(|e| e.to_string())
}

/// Follows the provider deletion link to remove the online copy.
///
/// The link is read from the database and used immediately; it is never sent to
/// the frontend, so the UI can offer this action without ever holding the
/// capability itself.
#[tauri::command]
pub async fn delete_capture_upload(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let entry = entry_of(&state, id)?;
        let delete_url = entry
            .delete_url
            .clone()
            .ok_or_else(|| "That capture has no deletion link.".to_string())?;

        kova_upload::vgy::visit_delete_url(&delete_url).map_err(describe)?;

        if let Some(history) = state.history() {
            history.clear_upload(id).map_err(describe)?;
            if !entry.path.exists() {
                history.remove(id).map_err(describe)?;
            }
        }
        state.notify_history_changed();
        Ok(())
    })
    .await
}

/// Drops rows whose file the user removed outside the app.
#[tauri::command]
pub async fn prune_missing(state: State<'_, Arc<AppState>>) -> CmdResult<u32> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let Some(history) = state.history() else {
            return Ok(0);
        };
        let removed = history.forget_missing_files().map_err(describe)?;
        state.notify_history_changed();
        Ok(removed)
    })
    .await
}

/// Sets the capture directory after checking it is usable.
#[tauri::command]
pub async fn set_capture_dir(state: State<'_, Arc<AppState>>, dir: String) -> CmdResult<String> {
    let state = Arc::clone(state.inner());
    blocking(move || {
        let path = PathBuf::from(dir.trim());
        if path.as_os_str().is_empty() {
            return Err("Choose a folder for your captures.".into());
        }
        if !path.is_absolute() {
            return Err("The capture folder must be an absolute path.".into());
        }
        // Fail here rather than at the moment of the user next screenshot.
        kova_screen_core::paths::ensure_dir(&path).map_err(describe)?;

        state
            .update_settings(|settings| settings.storage.capture_dir = Some(path.clone()))
            .map_err(describe)?;

        Ok(path.to_string_lossy().to_string())
    })
    .await
}

/// Triggers a capture from the UI, using the same path as the tray and hotkeys.
#[tauri::command]
pub fn run_action(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    action: String,
) -> CmdResult<()> {
    let action = match action.as_str() {
        "screenshot_region" => Action::ScreenshotRegion,
        "screenshot_fullscreen" => Action::ScreenshotFullscreen,
        "screenshot_all_monitors" => Action::ScreenshotAllMonitors,
        "screenshot_window" => Action::ScreenshotWindow,
        "screenshot_repeat_region" => Action::RepeatLastRegion,
        "record_mp4" => Action::RecordMp4,
        "record_gif" => Action::RecordGif,
        "stop_recording" => Action::StopRecording,
        other => return Err(format!("Unknown action: {other}")),
    };

    // Hide the window that triggered it, or it would appear in the screenshot.
    if !matches!(action, Action::StopRecording) {
        for label in [crate::windows::SETTINGS, crate::windows::HISTORY] {
            if let Some(window) = app.get_webview_window(label) {
                let _ = window.hide();
            }
        }
    }

    actions::dispatch(state.inner().clone(), action);
    Ok(())
}

/// Whether a recording is currently running, for the UI to reflect.
#[tauri::command]
pub fn recording_status(state: State<'_, Arc<AppState>>) -> CmdResult<bool> {
    Ok(state.is_recording())
}

/// Registers every command with the Tauri builder.
///
/// Concrete in the runtime rather than generic: the commands take a plain
/// `AppHandle`, which is `AppHandle<Wry>`, so a generic runtime here would not
/// satisfy the argument bounds.
pub fn handlers() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        get_settings,
        save_settings,
        set_user_key,
        test_user_key,
        get_history,
        open_capture,
        reveal_capture,
        open_capture_folder,
        copy_capture_file,
        copy_capture_image,
        pin_capture,
        copy_capture_path,
        copy_capture_url,
        upload_capture,
        delete_capture_file,
        forget_capture,
        delete_capture_upload,
        prune_missing,
        set_capture_dir,
        run_action,
        recording_status,
        open_releases,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use kova_screen_core::settings::HotkeySettings;

    #[test]
    fn screenshot_image_rejects_unknown_history_ids() {
        let state = AppState::for_test(Settings::default());
        for id in [-1, 0, 1, i64::MAX] {
            assert_eq!(
                screenshot_image(&state, id).unwrap_err(),
                "That capture is no longer in the history."
            );
        }
    }

    #[test]
    fn screenshot_image_rejects_recordings_and_missing_files_without_a_desktop() {
        let state = AppState::for_test(Settings::default());
        let history = state.history().unwrap();
        for kind in [
            kova_history::CaptureKind::Gif,
            kova_history::CaptureKind::Video,
            kova_history::CaptureKind::Screenshot,
        ] {
            let id = history
                .insert(&kova_history::NewEntry {
                    path: std::env::temp_dir()
                        .join(format!("kova-pin-missing-{}-{kind:?}", std::process::id())),
                    kind,
                    size_bytes: 0,
                    width: 2,
                    height: 2,
                })
                .unwrap();
            let error = screenshot_image(&state, id).unwrap_err();
            if kind == kova_history::CaptureKind::Screenshot {
                assert_eq!(error, "That file no longer exists.");
            } else {
                assert!(error.contains("Only screenshots"));
            }
        }
    }

    #[test]
    fn screenshot_image_decodes_history_file_and_rejects_corruption() {
        let state = AppState::for_test(Settings::default());
        let path = std::env::temp_dir().join(format!("kova-pin-image-{}.png", std::process::id()));
        let pixels = vec![24, 48, 96, 255, 128, 64, 32, 255];
        let bitmap = kova_screen_core::Bitmap::from_raw(
            2,
            1,
            kova_screen_core::PixelFormat::Bgra8,
            pixels.clone(),
        )
        .unwrap();
        let encoded = kova_encode::still::encode_still(
            &bitmap,
            kova_screen_core::settings::ImageFormat::Png,
            100,
        )
        .unwrap();
        std::fs::write(&path, &encoded).unwrap();
        let id = state
            .history()
            .unwrap()
            .insert(&kova_history::NewEntry {
                path: path.clone(),
                kind: kova_history::CaptureKind::Screenshot,
                size_bytes: encoded.len() as u64,
                width: 2,
                height: 1,
            })
            .unwrap();
        let decoded = screenshot_image(&state, id);
        std::fs::write(&path, b"broken image").unwrap();
        let corrupt = screenshot_image(&state, id);
        std::fs::remove_file(&path).unwrap();
        let (decoded, clipboard_png) = decoded.unwrap();
        assert_eq!(decoded.data(), pixels);
        assert_eq!(clipboard_png, encoded);
        assert!(corrupt.unwrap_err().contains("could not decode the image"));
    }

    #[test]
    fn no_command_returns_the_user_key() {
        // The security property this module exists to hold: the key can be
        // written and its presence queried, but never read back.
        //
        // Only the code above the test module is scanned, because this test
        // necessarily mentions the very name it is looking for.
        let source = include_str!("commands.rs");
        let commands = source
            .split_once("#[cfg(test)]")
            .map(|(before, _)| before)
            .expect("the test module marker");

        assert!(
            !commands.contains("credentials::load"),
            "a command reads the user key back into the frontend"
        );
        assert!(commands.contains("credentials::exists"));
        assert!(commands.contains("credentials::store"));
    }

    #[test]
    fn the_settings_view_carries_no_secret_field() {
        let view = SettingsView {
            settings: Settings::default(),
            has_user_key: true,
            hotkey_failures: Vec::new(),
            capture_dir: "C:\\captures".into(),
            version: "0.1.0",
            webp_is_lossless: true,
        };
        let json = serde_json::to_string(&view).unwrap().to_lowercase();
        assert!(json.contains("has_user_key"));
        assert!(!json.contains("userkey"));
        assert!(
            !json.contains("user_key\":\""),
            "a key value was serialised"
        );
    }

    #[test]
    fn the_history_view_exposes_deletion_capability_without_its_link() {
        let view = HistoryEntryView {
            entry: Entry {
                id: 1,
                path: PathBuf::from(r"C:\captures\one.png"),
                file_name: "one.png".into(),
                kind: kova_history::CaptureKind::Screenshot,
                created_at: 0,
                size_bytes: 1,
                width: 1,
                height: 1,
                upload_state: UploadState::Uploaded,
                page_url: Some("https://vgy.me/one".into()),
                direct_url: Some("https://i.vgy.me/one.png".into()),
                delete_url: Some("https://vgy.me/delete/secret".into()),
            },
            local_exists: false,
            can_delete_online: true,
        };
        let json = serde_json::to_string(&view).unwrap();
        assert!(json.contains("\"can_delete_online\":true"));
        assert!(!json.contains("delete/secret"));
        assert!(!json.contains("delete_url"));
    }

    #[test]
    fn hotkeys_that_differ_only_in_spelling_are_a_conflict() {
        let hotkeys = HotkeySettings {
            record_gif: "shift+Control+r".into(),
            all_monitors_screenshot: "Shift+PrtSc".into(),
            ..Default::default()
        };
        let conflicts = hotkey_conflicts(&hotkeys);
        assert_eq!(conflicts.len(), 2, "{conflicts:?}");
        assert!(hotkey_conflicts(&HotkeySettings::default()).is_empty());
    }

    #[test]
    fn hotkey_action_ids_get_readable_labels() {
        assert_eq!(humanise("region_screenshot"), "Region screenshot");
        assert_eq!(humanise("record_mp4"), "Record MP4");
        for (id, _) in HotkeySettings::default().bindings() {
            assert!(
                humanise(id).starts_with(char::is_uppercase),
                "{id} has no label"
            );
        }
        // An unknown id still reads as words rather than a raw identifier.
        assert_eq!(humanise("some_new_action"), "some new action");
    }
}
