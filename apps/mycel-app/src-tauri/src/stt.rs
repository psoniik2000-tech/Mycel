//! Voice → text on this device: whisper.cpp, and Vosk's Russian zipformer (ONNX Runtime). Models
//! are downloaded once into the data folder and checked by SHA-256; the sound (16 kHz mono PCM
//! decoded by the WebView) never leaves the device, and the text is kept only in the local DB.

use crate::{App, R, data_dir, err};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager, State};

/// A file under `stt/`: name, URL, SHA-256, size. Whisper models as in the git-lfs pointers of
/// huggingface.co/ggerganov/whisper.cpp; Vosk 0.54 (zipformer transducer, Russian, Apache-2.0,
/// Common Voice WER 6.1, no punctuation) from huggingface.co/alphacep/vosk-model-ru at a commit.
type File = (&'static str, &'static str, &'static str, u64);
const WHISPER: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";
const VOSK: &str = "https://huggingface.co/alphacep/vosk-model-ru/resolve/df6a54a4d8e5d43e82675e4f5dba2d507731a0d1/";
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
/// Stored flat in `vosk-ru/`.
const VOSK_FILES: [File; 4] = [
    (
        "am-onnx/encoder.int8.onnx",
        VOSK,
        "eb6c12fbad810d5bc3e427802e604604c69b5943a91feebc43424dd09d9ec407",
        70876638,
    ),
    (
        "am-onnx/decoder.onnx",
        VOSK,
        "dcbe1ffa0211e77ca6d3a80164df13fbda3ec00e47d12b9f449f89572df12136",
        2093080,
    ),
    (
        "am-onnx/joiner.int8.onnx",
        VOSK,
        "93f2e1d12b78d53e7802f1606488c14bb3d764b15fadf5ef6c022f6ba1fa40f7",
        259417,
    ),
    (
        "lang/tokens.txt",
        VOSK,
        "93bbbc0bae6b78c0bbb743d4aa9fded3bb5ff3aac5f0200e3a769a5a05e0fdf6",
        6388,
    ),
];

/// Settings: "auto" (default: Whisper base tells Russian from English, Russian → Vosk,
/// else Whisper base), "fast" (Whisper base only) or "accurate" (Whisper small only).
/// Each entry: (path under `stt/`, URL, SHA-256, size).
fn files(model: &str) -> Vec<(String, String, &'static str, u64)> {
    let w = |f: File, to: String| (to, format!("{}{}", f.1, f.0), f.2, f.3);
    match model {
        "fast" => vec![w(BASE, BASE.0.into())],
        "accurate" => vec![w(SMALL, SMALL.0.into())],
        _ => {
            let mut v = vec![w(BASE, BASE.0.into())];
            for f in VOSK_FILES {
                v.push(w(f, format!("vosk-ru/{}", f.0.rsplit('/').next().unwrap())));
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

/// Settings: frees the disk space (all models). Off the main thread: it waits for a running
/// recognition to let go of the model.
#[tauri::command(async)]
pub fn stt_delete(app: AppHandle) -> R<()> {
    #[cfg(any(windows, target_arch = "aarch64"))]
    {
        *whisper::CTX.lock().unwrap() = None;
        *whisper::VOSK.lock().unwrap() = None;
    }
    let d = dir(&app)?;
    if d.exists() {
        std::fs::remove_dir_all(d).map_err(es)?;
    }
    Ok(())
}

/// The saved text of a message, if it was recognised before.
#[tauri::command]
pub fn transcript(st: State<'_, App>, space: String, id: String) -> R<Option<String>> {
    st.node_in(&space)?.transcript(&id).map_err(err)
}

/// The decrypted media file (`…/view/…`) as raw bytes for decoding: no asset-protocol/CORS in the way.
#[tauri::command(async)]
pub fn read_media(
    app: AppHandle,
    st: State<'_, App>,
    space: String,
    path: String,
) -> R<tauri::ipc::Response> {
    drop(st.node_in(&space)?);
    let allowed = crate::spaces::dir(&crate::data_dir(&app)?, &space)
        .join("view")
        .canonicalize()
        .map_err(es)?;
    let p = Path::new(&path).canonicalize().map_err(es)?;
    if p.parent() != Some(allowed.as_path()) {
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
    let h = |k| request.headers().get(k).and_then(|v| v.to_str().ok());
    let space = h("space").ok_or("session retired")?.to_owned();
    let n = st.node_in(&space)?;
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
        if emit.state::<App>().is_open(&space) {
            let _ = emit.emit("stt-segment", (&space, s));
        }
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
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    /// Loaded once (a second or two), dropped when the model is deleted or another one is chosen.
    pub static CTX: Mutex<Option<(PathBuf, WhisperContext)>> = Mutex::new(None);
    pub static VOSK: Mutex<Option<Vosk>> = Mutex::new(None);
    const S: usize = 16000;

    // Phones: only the big cores help, the little ones slow the whole step down.
    fn threads() -> usize {
        let max = if cfg!(target_os = "android") { 4 } else { 8 };
        std::thread::available_parallelism().map_or(4, |n| n.get().min(max))
    }

    fn params<'a>(lang: &'a str, secs: usize) -> FullParams<'a, 'a> {
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_language(Some(lang));
        p.set_n_threads(threads() as i32);
        // A short note needs a short window: the encoder costs ~ its length (1500 = 30 s).
        if secs < 28 {
            p.set_audio_ctx(((secs + 2) * 50) as i32);
        }
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        p
    }

    pub fn run(
        dir: &Path,
        model: &str,
        pcm: &[f32],
        progress: impl Fn(&str, i32) + Send + 'static,
    ) -> Result<String, String> {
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
        let mut lang = "ru";
        if model != "fast" && model != "accurate" {
            // Auto: Whisper's guess on the first 10 s, Russian → Vosk. lang_detect alone runs the
            // encoder over 30 s; a one-token pass first leaves the state on a short window.
            let head = &pcm[..pcm.len().min(10 * S)];
            let mut p = params("en", head.len() / S);
            p.set_max_tokens(1);
            p.set_single_segment(true);
            p.set_no_timestamps(true);
            state.full(p, head).map_err(|e| e.to_string())?;
            let (_, probs) = state.lang_detect(0, threads()).map_err(|e| e.to_string())?;
            let id = |l| whisper_rs::get_lang_id(l).unwrap_or(0) as usize;
            if probs[id("en")] <= probs[id("ru")] {
                drop(state);
                drop(ctx);
                return vosk(dir, pcm, progress);
            }
            lang = "en";
        }
        let mut p = params(lang, pcm.len() / S);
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

    /// Vosk: windows of up to 22 s, cut at the quietest 0.1 s after 15 s; the text grows window
    /// by window. The model has no punctuation: a capital first letter and a final period.
    fn vosk(dir: &Path, pcm: &[f32], progress: impl Fn(&str, i32)) -> Result<String, String> {
        let mut v = VOSK.lock().unwrap();
        if v.is_none() {
            let m = Vosk::load(&dir.join("vosk-ru"))
                .map_err(|e| format!("Модель не загрузилась: {e}"))?;
            *v = Some(m);
        }
        let v = v.as_mut().unwrap();
        let sentence = |t: &str| {
            let mut c = t.chars();
            c.next()
                .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        };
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
            let t = v.text(&pcm[at..end]).map_err(|e| e.to_string())?;
            let t = t.trim();
            if !t.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(t);
            }
            at = end;
            progress(&sentence(&text), (at * 100 / pcm.len()) as i32);
        }
        let text = sentence(&text);
        Ok(if text.is_empty() { text } else { text + "." })
    }

    const WIN: usize = 400;
    const FFT: usize = 512;
    const MELS: usize = 80;

    /// Icefall zipformer transducer: Kaldi fbank (80 mels 20–7600 Hz, 25/10 ms Povey window,
    /// pre-emphasis 0.97, no edge snipping), greedy search with a 2-token decoder context.
    pub struct Vosk {
        enc: ort::session::Session,
        dec: ort::session::Session,
        join: ort::session::Session,
        tokens: Vec<String>,
        fb: Vec<[f32; FFT / 2]>,
        win: [f32; WIN],
    }

    impl Vosk {
        fn load(dir: &Path) -> Result<Self, String> {
            let open = |f: &str| -> Result<ort::session::Session, String> {
                ort::session::Session::builder()
                    .map_err(|e| e.to_string())?
                    .with_intra_threads(threads())
                    .map_err(|e| e.to_string())?
                    .commit_from_file(dir.join(f))
                    .map_err(|e| e.to_string())
            };
            let tokens = std::fs::read_to_string(dir.join("tokens.txt"))
                .map_err(|e| e.to_string())?
                .lines()
                .map(|l| l.rsplit_once(' ').map_or(l, |(t, _)| t).replace('▁', " "))
                .collect();
            let mel = |f: f32| 1127.0 * (1.0 + f / 700.0).ln();
            let (lo, hi) = (mel(20.0), mel(7600.0));
            let d = (hi - lo) / (MELS + 1) as f32;
            let fb = (0..MELS)
                .map(|b| {
                    let (l, c, r) = (
                        lo + b as f32 * d,
                        lo + (b + 1) as f32 * d,
                        lo + (b + 2) as f32 * d,
                    );
                    std::array::from_fn(|i| {
                        let m = mel(i as f32 * S as f32 / FFT as f32);
                        if m <= l || m >= r {
                            0.0
                        } else if m <= c {
                            (m - l) / (c - l)
                        } else {
                            (r - m) / (r - c)
                        }
                    })
                })
                .collect();
            let win = std::array::from_fn(|i| {
                let x = std::f32::consts::TAU * i as f32 / (WIN - 1) as f32;
                (0.5 - 0.5 * x.cos()).powf(0.85)
            });
            Ok(Self {
                enc: open("encoder.int8.onnx")?,
                dec: open("decoder.onnx")?,
                join: open("joiner.int8.onnx")?,
                tokens,
                fb,
                win,
            })
        }

        fn fbank(&self, pcm: &[f32]) -> (Vec<f32>, usize) {
            let n = pcm.len();
            let t = (n + 80) / 160;
            let mut x = vec![0f32; t * MELS];
            for f in 0..t {
                // Frames centred on the 10 ms grid, mirrored at the edges (Kaldi snip_edges=false).
                let mut fr: [f32; WIN] = std::array::from_fn(|i| {
                    let j = (f * 160 + 80 + i) as isize - 200;
                    let j = if j < 0 {
                        -j - 1
                    } else if j as usize >= n {
                        2 * n as isize - j - 1
                    } else {
                        j
                    };
                    pcm[j.clamp(0, n as isize - 1) as usize]
                });
                let mean = fr.iter().sum::<f32>() / WIN as f32;
                fr.iter_mut().for_each(|v| *v -= mean);
                for i in (1..WIN).rev() {
                    fr[i] -= 0.97 * fr[i - 1];
                }
                fr[0] -= 0.97 * fr[0];
                let mut re = [0f32; FFT];
                let mut im = [0f32; FFT];
                for i in 0..WIN {
                    re[i] = fr[i] * self.win[i];
                }
                fft(&mut re, &mut im);
                let pw: [f32; FFT / 2] = std::array::from_fn(|k| re[k] * re[k] + im[k] * im[k]);
                for (m, fb) in self.fb.iter().enumerate() {
                    let e: f32 = fb.iter().zip(&pw).map(|(a, b)| a * b).sum();
                    x[f * MELS + m] = e.max(f32::EPSILON).ln();
                }
            }
            (x, t)
        }

        fn text(&mut self, pcm: &[f32]) -> ort::Result<String> {
            if pcm.len() < WIN {
                return Ok(String::new());
            }
            use ort::value::Tensor;
            let (x, t) = self.fbank(pcm);
            let out = self.enc.run(ort::inputs![
                Tensor::from_array(([1, t, MELS], x))?,
                Tensor::from_array(([1], vec![t as i64]))?,
            ])?;
            let (shape, enc) = out[0].try_extract_tensor::<f32>()?;
            let dim = shape[2] as usize;
            let mut hyp: Vec<i64> = vec![0, 0];
            let decode = |dec: &mut ort::session::Session, h: &[i64]| -> ort::Result<Vec<f32>> {
                let o = dec.run(ort::inputs![Tensor::from_array((
                    [1, 2],
                    h[h.len() - 2..].to_vec()
                ))?])?;
                Ok(o[0].try_extract_tensor::<f32>()?.1.to_vec())
            };
            let mut d = decode(&mut self.dec, &hyp)?;
            let mut s = String::new();
            for e in enc.chunks(dim) {
                let o = self.join.run(ort::inputs![
                    Tensor::from_array(([1, dim], e.to_vec()))?,
                    Tensor::from_array(([1, d.len()], d.clone()))?,
                ])?;
                let (_, l) = o[0].try_extract_tensor::<f32>()?;
                let y = (0..l.len()).max_by(|&a, &b| l[a].total_cmp(&l[b])).unwrap();
                // 0 is <blk>, 2 <unk>.
                if y != 0 {
                    if y != 2 {
                        s.push_str(&self.tokens[y]);
                    }
                    hyp.push(y as i64);
                    d = decode(&mut self.dec, &hyp)?;
                }
            }
            Ok(s)
        }
    }

    /// In-place radix-2 FFT.
    fn fft(re: &mut [f32; FFT], im: &mut [f32; FFT]) {
        let mut j = 0;
        for i in 1..FFT {
            let mut bit = FFT >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= FFT {
            let a = -std::f32::consts::TAU / len as f32;
            for i in (0..FFT).step_by(len) {
                for k in 0..len / 2 {
                    let (c, s) = ((a * k as f32).cos(), (a * k as f32).sin());
                    let (p, q) = (i + k, i + k + len / 2);
                    let (tr, ti) = (re[q] * c - im[q] * s, re[q] * s + im[q] * c);
                    re[q] = re[p] - tr;
                    im[q] = im[p] - ti;
                    re[p] += tr;
                    im[p] += ti;
                }
            }
            len <<= 1;
        }
    }
}

#[cfg(not(any(windows, target_arch = "aarch64")))]
fn run(_dir: &Path, _model: &str, _pcm: &[f32], _: impl Fn(&str, i32)) -> Result<String, String> {
    Err("Расшифровка на этом устройстве не поддерживается".into())
}
