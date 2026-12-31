#[cfg(not(target_os = "android"))]
use anyhow::Context;
use anyhow::Result;
use eframe::egui;
use std::path::PathBuf;
#[cfg(target_os = "android")]
mod android;
#[path = "../../mycel-app/src-tauri/src/dir_errors.rs"]
mod dir_errors;
#[path = "../../mycel-app/src-tauri/src/link_preview.rs"]
mod link_preview;
#[path = "../../mycel-app/src-tauri/src/media_format.rs"]
mod media_format;
mod model;
mod notices;
#[path = "../../mycel-app/src-tauri/src/recognizer.rs"]
mod recognizer;
#[cfg(windows)]
mod shell;
#[allow(dead_code)]
#[path = "../../mycel-app/src-tauri/src/spaces.rs"]
mod spaces;
mod speech;
mod ui;
#[allow(dead_code, unused_imports)]
#[path = "../../mycel-app/src-tauri/src/vault.rs"]
mod vault;
mod video;
#[cfg(windows)]
#[path = "../../mycel-app/src-tauri/src/video_win.rs"]
mod video_win;
mod voice;
#[cfg(windows)]
#[path = "../../mycel-app/src-tauri/src/win_popup.rs"]
mod win_popup;

#[cfg(not(target_os = "android"))]
pub fn desktop() -> Result<()> {
    let root = match std::env::var_os("MYCEL_DIR") {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(std::env::var_os("APPDATA").context("Отсутствует APPDATA")?)
            .join("org.mycel.app"),
    };
    std::fs::create_dir_all(&root)?;
    let guard = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("native.lock"))?;
    if let Err(e) = fs2::FileExt::try_lock_exclusive(&guard) {
        #[cfg(windows)]
        if e.raw_os_error() == Some(33) {
            return shell::activate(&root);
        }
        return Err(e).context("Mycel уже открыт");
    }
    run(root, eframe::NativeOptions::default())
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    let Some(files) = app.internal_data_path() else {
        return;
    };
    let root = if files.ends_with("files") {
        files.parent().unwrap_or(&files).to_owned()
    } else {
        files
    };
    if let Err(e) = android::bind_activity(&app) {
        eprintln!("Mycel Android activity: {e}");
        return;
    }
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    if let Err(e) = run(root, options) {
        eprintln!("Mycel: {e}")
    }
    android::unbind_activity();
}

fn run(root: PathBuf, mut options: eframe::NativeOptions) -> Result<()> {
    options.viewport = egui::ViewportBuilder::default()
        .with_inner_size([1100., 745.])
        .with_min_inner_size([330., 440.]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../mycel-app/src-tauri/icons/128x128.png"
    )) {
        options.viewport = options.viewport.with_icon(icon);
    }
    options.vsync = true;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let _guard = rt.enter();
    eframe::run_native(
        "Mycel",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "android")]
            android::attach(Some(cc.egui_ctx.clone()));
            #[cfg(windows)]
            let shell = shell::Shell::attach(cc, &root);
            #[allow(unused_mut)]
            let mut app = ui::App::new(root, &cc.egui_ctx);
            #[cfg(windows)]
            app.attach_shell(shell);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
