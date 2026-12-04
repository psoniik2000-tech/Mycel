//! Voice → text on this device (whisper.cpp). The model is downloaded once into the data folder
//! and checked by SHA-256; the sound (16 kHz mono PCM decoded by the WebView) never leaves the
//! device, and the text is kept only in the local DB.

use crate::{App, R, data_dir, err};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, State};

const NAME: &str = "ggml-small-q5_1.bin";
const URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin";
const SHA256: &str = "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";

static DOWNLOAD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Serialize, Clone)]
struct Progress {
    done: u64,
    total: u64,
}

fn es(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn model(app: &AppHandle) -> R<PathBuf> {
    Ok(data_dir(app)?.join("stt").join(NAME))
}

fn sha256(p: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether the model is downloaded.
#[tauri::command]
pub fn stt_model(app: AppHandle) -> R<bool> {
    Ok(model(&app)?.exists())
}

/// Downloads the model (`stt-progress` events) and checks its hash.
#[tauri::command]
pub async fn stt_download(app: AppHandle) -> R<()> {
    let _one = DOWNLOAD.lock().await;
    let to = model(&app)?;
    if to.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(to.parent().unwrap()).map_err(es)?;
    let part = to.with_extension("part");
    let emit = app.clone();
    mycel_core::https_download(URL, &part, move |done, total| {
        let _ = emit.emit("stt-progress", Progress { done, total });
    })
    .await
    .map_err(|e| format!("Не удалось скачать модель: {e}"))?;
    let p = part.clone();
    let hash = tauri::async_runtime::spawn_blocking(move || sha256(&p))
        .await
        .map_err(es)?
        .map_err(es)?;
    if hash != SHA256 {
        let _ = std::fs::remove_file(&part);
        return Err("Модель скачалась с ошибкой, попробуйте ещё раз".into());
    }
    std::fs::rename(&part, &to).map_err(es)
}

/// Settings: frees the disk space.
#[tauri::command]
pub fn stt_delete(app: AppHandle) -> R<()> {
    #[cfg(any(windows, target_arch = "aarch64"))]
    {
        *whisper::CTX.lock().unwrap() = None;
    }
    let p = model(&app)?;
    if p.exists() {
        std::fs::remove_file(p).map_err(es)?;
    }
    Ok(())
}

/// The saved text of a message, if it was recognised before.
#[tauri::command]
pub fn transcript(st: State<'_, App>, id: String) -> R<Option<String>> {
    st.node()?.transcript(&id).map_err(err)
}

/// Raw body: 16 kHz mono f32 little-endian PCM; header `id`: the message. Saves and returns the text.
#[tauri::command]
pub async fn transcribe(
    app: AppHandle,
    st: State<'_, App>,
    request: tauri::ipc::Request<'_>,
) -> R<String> {
    let n = st.node()?;
    let id = request
        .headers()
        .get("id")
        .and_then(|v| v.to_str().ok())
        .ok_or("no id")?
        .to_string();
    let pcm: Vec<f32> = crate::body(&request)?
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let path = model(&app)?;
    let text = tauri::async_runtime::spawn_blocking(move || run(&path, &pcm))
        .await
        .map_err(es)??;
    n.set_transcript(&id, &text).map_err(err)?;
    Ok(text)
}

#[cfg(any(windows, target_arch = "aarch64"))]
use whisper::run;

#[cfg(any(windows, target_arch = "aarch64"))]
mod whisper {
    use std::path::Path;
    use std::sync::Mutex;
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    /// Loaded once (a second or two), dropped when the model is deleted.
    pub static CTX: Mutex<Option<WhisperContext>> = Mutex::new(None);

    pub fn run(model: &Path, pcm: &[f32]) -> Result<String, String> {
        let mut ctx = CTX.lock().unwrap();
        if ctx.is_none() {
            *ctx = Some(
                WhisperContext::new_with_params(model, WhisperContextParameters::default())
                    .map_err(|e| format!("Модель не загрузилась: {e}"))?,
            );
        }
        let mut state = ctx
            .as_ref()
            .unwrap()
            .create_state()
            .map_err(|e| e.to_string())?;
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        // "auto" runs the encoder twice (detect, then transcribe): the app's speech is Russian.
        p.set_language(Some("ru"));
        // Phones: only the big cores help, the little ones slow the whole step down.
        let max = if cfg!(target_os = "android") { 4 } else { 8 };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(max));
        p.set_n_threads(threads as i32);
        // A short note needs a short window: the encoder costs ~ its length (1500 = 30 s).
        let secs = pcm.len() / 16000;
        if secs < 28 {
            p.set_audio_ctx(((secs + 2) * 50) as i32);
        }
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        state.full(p, pcm).map_err(|e| e.to_string())?;
        let mut text = String::new();
        for s in state.as_iter() {
            text.push_str(&s.to_str_lossy().map_err(|e| e.to_string())?);
        }
        Ok(text.trim().to_string())
    }
}

#[cfg(not(any(windows, target_arch = "aarch64")))]
fn run(_model: &Path, _pcm: &[f32]) -> Result<String, String> {
    Err("Расшифровка на этом устройстве не поддерживается".into())
}
