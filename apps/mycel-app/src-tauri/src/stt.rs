//! Voice → text on this device: whisper.cpp, and GigaAM (ONNX Runtime) for Russian. Models are
//! downloaded once into the data folder and checked by SHA-256; the sound (16 kHz mono PCM decoded by the WebView) never leaves the
//! device, and the text is kept only in the local DB.

use crate::{App, R, data_dir, err};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, State};

/// A file under `stt/`: name, URL, SHA-256, size. Whisper models as in the git-lfs pointers of
/// huggingface.co/ggerganov/whisper.cpp; GigaAM v3 e2e CTC (Russian with punctuation, MIT) as
/// int8 ONNX from huggingface.co/istupakov/gigaam-v3-onnx, pinned to its commit.
type File = (&'static str, &'static str, &'static str, u64);
const WHISPER: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";
const GIGA: &str = "https://huggingface.co/istupakov/gigaam-v3-onnx/resolve/322c3b29492673eb7d0b434bfa9dfb8653e34d02/";
const SMALL: File = (
    "ggml-small-q5_1.bin",
    WHISPER,
    "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    190085487,
);
const BASE: File = (
    "ggml-base-q5_1.bin",
    WHISPER,
    "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    59707625,
);
/// Stored as `gigaam/model.int8.onnx` + `gigaam/vocab.txt`: the names transcribe-rs looks for.
const GIGA_FILES: [(&str, &str, &str, u64); 2] = [
    (
        "v3_e2e_ctc.int8.onnx",
        "model.int8.onnx",
        "2e3fcb7a7b66030336fd10c2fcfb033bd1dc7e1bf238fe5cfd83b1d0cfc9d28e",
        224893347,
    ),
    (
        "v3_e2e_ctc_vocab.txt",
        "vocab.txt",
        "142de7570b3de5b3035ce111a89c228e80e6085273731d944093ddf24fa539cd",
        2007,
    ),
];

/// Settings: "auto" (default: Whisper base tells Russian from English, Russian → GigaAM,
/// else Whisper base), "fast" (Whisper base only) or "accurate" (Whisper small only).
/// Each entry: (path under `stt/`, URL, SHA-256, size).
fn files(model: &str) -> Vec<(String, String, &'static str, u64)> {
    let w = |f: File| (f.0.to_string(), format!("{}{}", f.1, f.0), f.2, f.3);
    match model {
        "fast" => vec![w(BASE)],
        "accurate" => vec![w(SMALL)],
        _ => {
            let mut v = vec![w(BASE)];
            for (src, name, sha, size) in GIGA_FILES {
                v.push((format!("gigaam/{name}"), format!("{GIGA}{src}"), sha, size));
            }
            v
        }
    }
}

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

fn dir(app: &AppHandle) -> R<PathBuf> {
    Ok(data_dir(app)?.join("stt"))
}

fn sha256(p: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether the model is downloaded.
#[tauri::command]
pub fn stt_model(app: AppHandle, model: String) -> R<bool> {
    let d = dir(&app)?;
    Ok(files(&model).iter().all(|f| d.join(&f.0).exists()))
}

/// Downloads the model's files (`stt-progress` events over all of them) and checks their hashes.
#[tauri::command]
pub async fn stt_download(app: AppHandle, model: String) -> R<()> {
    let _one = DOWNLOAD.lock().await;
    let fs = files(&model);
    let total: u64 = fs.iter().map(|f| f.3).sum();
    let mut before = 0;
    for (name, url, sha, size) in fs {
        let to = dir(&app)?.join(&name);
        if !to.exists() {
            std::fs::create_dir_all(to.parent().unwrap()).map_err(es)?;
            let part = to.with_extension("part");
            let emit = app.clone();
            mycel_core::https_download(&url, &part, move |done, _| {
                let done = before + done;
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
            std::fs::rename(&part, &to).map_err(es)?;
        }
        before += size;
    }
    Ok(())
}

/// Settings: frees the disk space (all models).
#[tauri::command]
pub fn stt_delete(app: AppHandle) -> R<()> {
    #[cfg(any(windows, target_arch = "aarch64"))]
    {
        *whisper::CTX.lock().unwrap() = None;
        *whisper::GIGA.lock().unwrap() = None;
    }
    let d = dir(&app)?;
    if d.exists() {
        std::fs::remove_dir_all(d).map_err(es)?;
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

/// Raw body: 16 kHz mono f32 little-endian PCM; headers `id`: the message, `model`: see [`files`].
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

#[cfg(any(windows, target_arch = "aarch64"))]
use whisper::run;

#[cfg(any(windows, target_arch = "aarch64"))]
mod whisper {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use transcribe_rs::onnx::{Quantization, gigaam};
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    /// Loaded once (a second or two), dropped when the model is deleted or another one is chosen.
    pub static CTX: Mutex<Option<(PathBuf, WhisperContext)>> = Mutex::new(None);
    pub static GIGA: Mutex<Option<gigaam::GigaAMModel>> = Mutex::new(None);

    pub fn run(
        dir: &Path,
        model: &str,
        pcm: &[f32],
        progress: impl Fn(&str, i32) + Send + 'static,
    ) -> Result<String, String> {
        // Auto: GigaAM, unless its first window comes out mostly in Latin letters (English).
        let auto = model != "fast" && model != "accurate";
        if auto && let Some(text) = giga(dir, pcm, &progress)? {
            return Ok(text);
        }
        let file = if model == "accurate" {
            super::SMALL.0
        } else {
            super::BASE.0
        };
        let path = dir.join(file);
        let mut ctx = CTX.lock().unwrap();
        if ctx.as_ref().is_none_or(|(p, _)| *p != path) {
            *ctx = None;
            let c = WhisperContext::new_with_params(&path, WhisperContextParameters::default())
                .map_err(|e| format!("Модель не загрузилась: {e}"))?;
            *ctx = Some((path, c));
        }
        let mut state = ctx
            .as_ref()
            .unwrap()
            .1
            .create_state()
            .map_err(|e| e.to_string())?;
        let lang = if auto { "en" } else { "ru" };
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_language(Some(lang));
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

    /// GigaAM (trained on short utterances): windows of up to 22 s, cut at the quietest 0.1 s
    /// after 15 s; the text grows window by window. `None`: the first window is not Russian.
    fn giga(
        dir: &Path,
        pcm: &[f32],
        progress: &impl Fn(&str, i32),
    ) -> Result<Option<String>, String> {
        let mut g = GIGA.lock().unwrap();
        if g.is_none() {
            let m = gigaam::GigaAMModel::load(&dir.join("gigaam"), &Quantization::Int8)
                .map_err(|e| format!("Модель не загрузилась: {e}"))?;
            *g = Some(m);
        }
        let g = g.as_mut().unwrap();
        const S: usize = 16000;
        let (mut text, mut at) = (String::new(), 0);
        progress("", 0);
        while at < pcm.len() {
            let end = if pcm.len() - at <= 22 * S {
                pcm.len()
            } else {
                let loud = |i: usize| pcm[i..i + S / 10].iter().map(|x| x * x).sum::<f32>();
                (at + 15 * S..at + 22 * S - S / 10)
                    .step_by(S / 20)
                    .min_by(|&a, &b| loud(a).total_cmp(&loud(b)))
                    .unwrap()
                    + S / 20
            };
            let r = g
                .transcribe_with(&pcm[at..end], &gigaam::GigaAMParams::default())
                .map_err(|e| e.to_string())?;
            let t = r.text.trim();
            if at == 0 {
                let n = |f: fn(&char) -> bool| t.chars().filter(f).count();
                if n(char::is_ascii_alphabetic) > n(|c| c.is_alphabetic() && !c.is_ascii()) {
                    return Ok(None);
                }
            }
            if !t.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(t);
            }
            at = end;
            progress(&text, (at * 100 / pcm.len()) as i32);
        }
        Ok(Some(text))
    }
}

#[cfg(not(any(windows, target_arch = "aarch64")))]
fn run(_dir: &Path, _model: &str, _pcm: &[f32], _: impl Fn(&str, i32)) -> Result<String, String> {
    Err("Расшифровка на этом устройстве не поддерживается".into())
}
