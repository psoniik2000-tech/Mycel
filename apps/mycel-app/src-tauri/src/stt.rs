//! Voice → text on this device (whisper.cpp). The model is downloaded once into the data folder
//! and checked by SHA-256; the sound (16 kHz mono PCM decoded by the WebView) never leaves the
//! device, and the text is kept only in the local DB.

use crate::{App, R, data_dir, err};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, State};

/// Settings: "fast" (base, ~60 MB, worse on Russian) or anything else = accurate (small, 190 MB).
/// Name and SHA-256 as in the git-lfs pointers of huggingface.co/ggerganov/whisper.cpp.
const MODELS: [(&str, &str); 2] = [
    (
        "ggml-small-q5_1.bin",
        "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    ),
    (
        "ggml-base-q5_1.bin",
        "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    ),
];

static DOWNLOAD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn spec(model: &str) -> (&'static str, &'static str) {
    MODELS[(model == "fast") as usize]
}

fn path(app: &AppHandle, model: &str) -> R<PathBuf> {
    Ok(data_dir(app)?.join("stt").join(spec(model).0))
}

fn sha256(p: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether the model is downloaded.
#[tauri::command]
pub fn stt_model(app: AppHandle, model: String) -> R<bool> {
    Ok(path(&app, &model)?.exists())
}

/// Downloads the model (`stt-progress` events) and checks its hash.
#[tauri::command]
pub async fn stt_download(app: AppHandle, model: String) -> R<()> {
    let _one = DOWNLOAD.lock().await;
    let (name, sha) = spec(&model);
    let to = path(&app, &model)?;
    if to.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(to.parent().unwrap()).map_err(es)?;
    let part = to.with_extension("part");
    let emit = app.clone();
    let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{name}");
    mycel_core::https_download(&url, &part, move |done, total| {
        let _ = emit.emit("stt-progress", Progress { done, total });
    })
    .await
    .map_err(|e| format!("Не удалось скачать модель: {e}"))?;
    let p = part.clone();
    let hash = tauri::async_runtime::spawn_blocking(move || sha256(&p))
        .await
        .map_err(es)?
        .map_err(es)?;
    if hash != sha {
        let _ = std::fs::remove_file(&part);
        return Err("Модель скачалась с ошибкой, попробуйте ещё раз".into());
    }
    std::fs::rename(&part, &to).map_err(es)
}

/// Settings: frees the disk space (both models).
#[tauri::command]
pub fn stt_delete(app: AppHandle) -> R<()> {
    #[cfg(any(windows, target_arch = "aarch64"))]
    {
        *whisper::CTX.lock().unwrap() = None;
    }
    for (name, _) in MODELS {
        let p = data_dir(&app)?.join("stt").join(name);
        if p.exists() {
            std::fs::remove_file(p).map_err(es)?;
        }
    }
    Ok(())
}

/// The saved text of a message, if it was recognised before.
#[tauri::command]
pub fn transcript(st: State<'_, App>, id: String) -> R<Option<String>> {
    st.node()?.transcript(&id).map_err(err)
}

/// The decrypted media file (`…/view/…`) as raw bytes for decoding: no asset-protocol/CORS in the way.
#[tauri::command]
pub fn read_media(path: String) -> R<tauri::ipc::Response> {
    let p = Path::new(&path);
    if p.parent().and_then(|d| d.file_name()) != Some("view".as_ref()) {
        return Err("not a media file".into());
    }
    Ok(tauri::ipc::Response::new(std::fs::read(p).map_err(es)?))
}

/// Raw body: 16 kHz mono f32 little-endian PCM; headers `id`: the message, `model`: see [`MODELS`].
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
    let path = path(&app, h("model").unwrap_or(""))?;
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
    let text = tauri::async_runtime::spawn_blocking(move || run(&path, &pcm, progress))
        .await
        .map_err(es)??;
    n.set_transcript(&id, &text).map_err(err)?;
    Ok(text)
}

#[cfg(any(windows, target_arch = "aarch64"))]
use whisper::run;

#[cfg(any(windows, target_arch = "aarch64"))]
mod whisper {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    /// Loaded once (a second or two), dropped when the model is deleted or another one is chosen.
    pub static CTX: Mutex<Option<(PathBuf, WhisperContext)>> = Mutex::new(None);

    pub fn run(
        model: &Path,
        pcm: &[f32],
        progress: impl Fn(&str, i32) + Send + 'static,
    ) -> Result<String, String> {
        let mut ctx = CTX.lock().unwrap();
        if ctx.as_ref().is_none_or(|(p, _)| p != model) {
            *ctx = None;
            let c = WhisperContext::new_with_params(model, WhisperContextParameters::default())
                .map_err(|e| format!("Модель не загрузилась: {e}"))?;
            *ctx = Some((model.into(), c));
        }
        let mut state = ctx
            .as_ref()
            .unwrap()
            .1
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
        // Text so far and percent, for the bubble while it runs.
        let so_far = Arc::new(Mutex::new((String::new(), 0)));
        let (s, f) = (so_far.clone(), Arc::new(progress));
        let g = f.clone();
        p.set_segment_callback_safe_lossy(move |d: whisper_rs::SegmentCallbackData| {
            let mut s = s.lock().unwrap();
            s.0.push_str(&d.text);
            g(&s.0, s.1);
        });
        p.set_progress_callback_safe(move |pct| {
            let mut s = so_far.lock().unwrap();
            s.1 = pct;
            f(&s.0, pct);
        });
        state.full(p, pcm).map_err(|e| e.to_string())?;
        let mut text = String::new();
        for s in state.as_iter() {
            text.push_str(&s.to_str_lossy().map_err(|e| e.to_string())?);
        }
        Ok(text.trim().to_string())
    }
}

#[cfg(not(any(windows, target_arch = "aarch64")))]
fn run(_model: &Path, _pcm: &[f32], _: impl Fn(&str, i32)) -> Result<String, String> {
    Err("Расшифровка на этом устройстве не поддерживается".into())
}
