//! Voice → text on this device: whisper.cpp, and Vosk's Russian zipformer (ONNX Runtime). Models
//! are downloaded once into the data folder and checked by SHA-256; the sound (16 kHz mono PCM
//! decoded by the WebView) never leaves the device, and the text is kept only in the local DB.

use crate::{App, R, data_dir, err};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, State};

#[path = "recognizer.rs"]
mod recognizer;
use recognizer::{ready, run};

#[derive(Serialize, Clone)]
struct Segment {
    id: String,
    text: String,
    pct: i32,
}

#[derive(Serialize, Clone)]
struct Progress {
    done: u64,
    total: u64,
}

fn es(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn dir(app: &AppHandle) -> R<PathBuf> {
    Ok(data_dir(app)?.join("stt"))
}

/// Whether the model is downloaded.
#[tauri::command]
pub fn stt_model(app: AppHandle, model: String) -> R<bool> {
    let d = dir(&app)?;
    Ok(ready(&d, &model))
}

/// Downloads the model's files (`stt-progress` events over all of them) and checks their hashes.
#[tauri::command]
pub async fn stt_download(app: AppHandle, model: String) -> R<()> {
    recognizer::download(&dir(&app)?, &model, move |done, total| {
        let _ = app.emit("stt-progress", Progress { done, total });
    })
    .await
}

/// Settings: frees the disk space (all models). Off the main thread: it waits for a running
/// recognition to let go of the model.
#[tauri::command(async)]
pub fn stt_delete(app: AppHandle) -> R<()> {
    recognizer::remove_models(&dir(&app)?)
}

/// The saved text of a message, if it was recognised before.
#[tauri::command]
pub fn transcript(st: State<'_, App>, id: String) -> R<Option<String>> {
    st.node()?.transcript(&id).map_err(err)
}

/// The decrypted media file (`…/view/…`) as raw bytes for decoding: no asset-protocol/CORS in the way.
#[tauri::command(async)]
pub fn read_media(path: String) -> R<tauri::ipc::Response> {
    let p = Path::new(&path);
    if p.parent().and_then(|d| d.file_name()) != Some("view".as_ref()) {
        return Err("not a media file".into());
    }
    Ok(tauri::ipc::Response::new(std::fs::read(p).map_err(es)?))
}

/// Raw body: 16 kHz mono f32 little-endian PCM; headers `id`: the message, `model`: see [`recognizer::files`].
/// Emits `stt-segment` (text so far) while it runs; saves and returns the text.
#[tauri::command]
pub async fn transcribe(
    app: AppHandle,
    st: State<'_, App>,
    request: tauri::ipc::Request<'_>,
) -> R<String> {
    let n = st.node()?;
    let h = |k| request.headers().get(k).and_then(|v| v.to_str().ok());
    let id = h("id").ok_or("no id")?.to_string();
    let (dir, model) = (dir(&app)?, h("model").unwrap_or("").to_string());
    let pcm: Vec<f32> = crate::body(&request)?
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let (emit, i) = (app.clone(), id.clone());
    let progress = move |text: &str, pct: i32| {
        let s = Segment {
            id: i.clone(),
            text: text.trim().into(),
            pct,
        };
        let _ = emit.emit("stt-segment", s);
    };
    let text = tauri::async_runtime::spawn_blocking(move || run(&dir, &model, &pcm, progress))
        .await
        .map_err(es)??;
    n.set_transcript(&id, &text).map_err(err)?;
    Ok(text)
}
