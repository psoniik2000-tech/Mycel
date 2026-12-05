//! In-app updates (start and Settings → Приложение): the newest GitHub release, its installer
//! downloaded to the temp folder with progress, then shown to the system installer (Android).
//! Windows goes through tauri-plugin-updater: `latest.json` of the newest release, installer checked
//! against the key in tauri.conf.json, then run in passive mode (Mycel quits, the new one starts).

use serde::Serialize;
#[cfg(not(windows))]
use std::path::Path;
use tauri::{AppHandle, Emitter};

#[cfg(not(windows))]
const RELEASES: &str = "https://api.github.com/repos/psoniik2000-tech/Mycel/releases/latest";
#[cfg(not(windows))]
const DOWNLOADS: &str = "https://github.com/psoniik2000-tech/Mycel/releases/download/";

#[derive(Serialize)]
pub struct Update {
    version: String,
    url: String,
}

#[derive(Serialize, Clone)]
struct Progress {
    done: u64,
    total: u64,
}

#[cfg(not(windows))]
/// The release asset of this platform: `Mycel-<ver>` followed by this suffix.
fn suffix() -> Option<&'static str> {
    if cfg!(target_os = "android") {
        Some("-android.apk")
    } else {
        None
    }
}

#[cfg(not(windows))]
/// `1.2.3` or `v1.2.3` → numbers; compared as lists, so 0.1.10 is newer than 0.1.9.
fn parts(v: &str) -> Option<Vec<u64>> {
    v.trim_start_matches('v')
        .split('.')
        .map(|p| p.parse().ok())
        .collect()
}

/// The newest signed release if it is newer than this app.
#[cfg(windows)]
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Option<Update>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let u = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    Ok(u.map(|u| Update {
        version: u.version,
        url: u.download_url.to_string(),
    }))
}

/// Downloads the installer (`update-progress` events), checks its signature, runs it; Mycel quits.
#[cfg(windows)]
#[tauri::command]
pub async fn update_install(app: AppHandle, url: String, version: String) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let _ = (url, version);
    let u = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Установлена последняя версия")?;
    let mut done = 0u64;
    u.download_and_install(
        |chunk, total| {
            done += chunk as u64;
            let _ = app.emit(
                "update-progress",
                Progress {
                    done,
                    total: total.unwrap_or(0),
                },
            );
        },
        || {},
    )
    .await
    .map_err(|e| e.to_string())
}

/// The newest release if it is newer than this app and has an installer for this platform.
#[cfg(not(windows))]
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Option<Update>, String> {
    let Some(suffix) = suffix() else {
        return Ok(None);
    };
    let json = mycel_core::https_text(RELEASES)
        .await
        .map_err(|e| e.to_string())?;
    let rel: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    let tag = rel["tag_name"].as_str().unwrap_or_default();
    let cur = app.package_info().version.to_string();
    let (Some(new), Some(old)) = (parts(tag), parts(&cur)) else {
        return Ok(None);
    };
    if new <= old {
        return Ok(None);
    }
    let version = tag.trim_start_matches('v').to_string();
    let want = format!("Mycel-{version}{suffix}");
    let url = rel["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str() == Some(want.as_str()))
        .and_then(|a| a["browser_download_url"].as_str());
    Ok(url.map(|url| Update {
        version,
        url: url.to_string(),
    }))
}

/// Downloads the installer (`update-progress` events), then runs it.
#[cfg(not(windows))]
#[tauri::command]
pub async fn update_install(app: AppHandle, url: String, version: String) -> Result<(), String> {
    let suffix = suffix().ok_or("Обновление для этой платформы не предусмотрено")?;
    // Only from this repository's release downloads: the URL comes from the page.
    if !url.starts_with(DOWNLOADS) || version.contains(['/', '\\']) {
        return Err("Неверная ссылка обновления".into());
    }
    let to = std::env::temp_dir().join(format!("Mycel-{version}{suffix}"));
    let emit = app.clone();
    mycel_core::https_download(&url, &to, move |done, total| {
        let _ = emit.emit("update-progress", Progress { done, total });
    })
    .await
    .map_err(|e| e.to_string())?;
    install(&app, &to)
}

/// Android: the system installer opens on the APK (`Update.kt`); the app stays up.
#[cfg(target_os = "android")]
fn install(_app: &AppHandle, file: &Path) -> Result<(), String> {
    crate::vault::with_class("org.mycel.app.Update", |env, class, ctx| {
        use jni::objects::{JObject, JValue};
        let path = JObject::from(env.new_string(file.to_string_lossy())?);
        env.call_static_method(
            class,
            "install",
            "(Landroid/content/Context;Ljava/lang/String;)V",
            &[JValue::Object(ctx), JValue::Object(&path)],
        )?;
        Ok(())
    })
}

#[cfg(not(any(windows, target_os = "android")))]
fn install(_app: &AppHandle, _file: &Path) -> Result<(), String> {
    Err("Обновление для этой платформы не предусмотрено".into())
}
