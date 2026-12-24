//! Updating from inside the app: asks this fork's latest release for a newer
//! version, and installs it only if it is signed with the fork's key. Set up
//! for Windows alone (tauri.windows.conf.json).

use tauri::AppHandle;

/// The newer version's number, or None.
#[cfg(windows)]
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    let update = updater.check().await.map_err(|e| e.to_string())?;
    Ok(update.map(|update| update.version))
}

/// Downloads and starts the installer. The app closes and comes back.
#[cfg(windows)]
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Err("There is no newer version.".into());
    };
    update.download_and_install(|_, _| {}, || {}).await.map_err(|e| e.to_string())
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn check_update(_app: AppHandle) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn install_update(_app: AppHandle) -> Result<(), String> {
    Err("Updates aren't set up for this system.".into())
}

#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}
