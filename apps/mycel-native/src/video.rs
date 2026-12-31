use crate::model::{Call, Id};
#[path = "clip.rs"]
pub mod clip;
#[path = "scan.rs"]
pub mod scan;
use anyhow::{Context, Result};
use eframe::egui;
use kessel_video as v;
use mycel_core::{Frame, KEY_REQUEST, Node, VIDEO_DELTA, VIDEO_KEY};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
#[derive(Clone)]
pub enum Source {
    Camera(String),
    Screen(String),
}
pub enum Cmd {
    #[cfg(target_os = "android")]
    Denied,
    Frame(Frame),
    Limit(bool),
    List(bool),
    Flip,
    Set(Option<Source>),
}
#[derive(Default)]
pub struct View {
    pub choices: Vec<(String, Source)>,
    pub error: String,
    pub showing: Option<bool>,
    pub images: HashMap<Id, (Instant, egui::TextureHandle)>,
}
pub struct Video {
    pub tx: mpsc::SyncSender<Cmd>,
    pub view: Arc<Mutex<View>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}
impl Drop for Video {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = self.tx.try_send(Cmd::Set(None));
    }
}
struct Capture {
    input: Box<dyn v::FrameSource>,
    encoder: Box<dyn v::VideoEncoder>,
    force: bool,
    last: Instant,
    seen: Instant,
    source: Source,
    period: Duration,
    limited: bool,
}
fn backend() -> Result<Arc<dyn v::VideoBackend>> {
    let config = v::SystemConfig::default();
    #[cfg(target_os = "android")]
    let config = {
        let mut cfg = config;
        cfg.android = Some(crate::android::video_context());
        cfg
    };
    Ok(v::system(config)?)
}

pub type Camera = (String, String);
pub type Cameras = mpsc::Receiver<Result<Vec<Camera>, String>>;

pub fn cameras(ctx: egui::Context) -> Cameras {
    let (result, list) = mpsc::channel();
    #[cfg(target_os = "android")]
    let command = {
        let (tx, rx) = mpsc::sync_channel(1);
        crate::android::request_video(false, tx);
        rx
    };
    thread::spawn(move || {
        let found = (|| -> Result<_> {
            #[cfg(target_os = "android")]
            anyhow::ensure!(
                matches!(
                    command.recv_timeout(Duration::from_secs(90)),
                    Ok(Cmd::List(false))
                ),
                "Нет разрешения на использование камеры"
            );
            let all = backend()?
                .cameras()
                .into_iter()
                .map(|c| (c.id, c.name))
                .collect::<Vec<_>>();
            anyhow::ensure!(!all.is_empty(), "Камеры не найдены");
            Ok(all)
        })();
        let _ = result.send(found.map_err(|e| e.to_string()));
        ctx.request_repaint();
    });
    list
}
fn quality(screen: bool, saver: bool) -> (u32, u32, u32, u32) {
    match (screen, saver) {
        (true, false) => (960, 540, 10, 750_000),
        (true, true) => (768, 432, 6, 320_000),
        (false, false) => (640, 360, 15, 440_000),
        (false, true) => (480, 270, 10, 190_000),
    }
}
fn open(backend: &dyn v::VideoBackend, source: &Source, saver: bool) -> Result<Capture> {
    let screen = matches!(source, Source::Screen(_));
    let (w, h, fps, bps) = quality(screen, saver);
    let constraints = v::CaptureConstraints::new(w, h, fps);
    let input = match source {
        Source::Camera(id) => backend.open_camera(Some(id), constraints, v::no_wake())?,
        Source::Screen(id) => backend.open_screen(
            &v::ScreenSelection::Listed(id.clone()),
            constraints,
            v::no_wake(),
        )?,
    };
    let mut config = v::EncoderConfig::new(v::CodecConfig::Vp8, w, h, fps, bps);
    config.keyframe_interval = Some(fps * 3);
    let encoder = backend.encoder(config, v::no_wake())?;
    Ok(Capture {
        input,
        encoder,
        force: true,
        last: Instant::now(),
        seen: Instant::now(),
        source: source.clone(),
        period: Duration::from_millis(900 / u64::from(fps)),
        limited: saver,
    })
}
fn display(ctx: &egui::Context, view: &Mutex<View>, id: Id, f: &v::VideoFrame) -> Result<()> {
    let (w, h) = v::fit_within(f.width, f.height, 1280, 720);
    let rgb = v::convert(f, w, h, v::PixelFormat::Rgba)?;
    let pixels = rgb.planes().context("Нет видеокадра")?.to_tight(w, h);
    let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels.data);
    let mut ui = view.lock().unwrap();
    if let Some((at, tex)) = ui.images.get_mut(&id) {
        *at = Instant::now();
        tex.set(image, egui::TextureOptions::LINEAR);
    } else {
        ui.images.insert(
            id,
            (
                Instant::now(),
                ctx.load_texture("call", image, egui::TextureOptions::LINEAR),
            ),
        );
    }
    ctx.request_repaint();
    Ok(())
}
impl Video {
    #[cfg(all(test, windows))]
    pub fn preview() -> Self {
        Self {
            tx: mpsc::sync_channel(1).0,
            view: Default::default(),
            stop: Default::default(),
        }
    }
    pub fn start(ctx: egui::Context, n: Arc<Node>, id: Call) -> Self {
        let (tx, rx) = mpsc::sync_channel(12);
        let view = Arc::new(Mutex::new(View::default()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let this = Self {
            tx,
            view: view.clone(),
            stop: stop.clone(),
        };
        thread::spawn(move || {
            let error = |s: String| {
                view.lock().unwrap().error = s;
                ctx.request_repaint()
            };
            let backend = match backend() {
                Ok(v) => v,
                Err(e) => {
                    error(e.to_string());
                    return;
                }
            };
            let mut cap: Option<Capture> = None;
            let mut decs = HashMap::<Id, Box<dyn v::VideoDecoder>>::new();
            let mut received = HashMap::<Id, Instant>::new();
            while !stop.load(std::sync::atomic::Ordering::Acquire) && n.call_id() == Some(id) {
                let interval = if cap.is_some() || !decs.is_empty() {
                    12
                } else {
                    300
                };
                let cmd = rx.recv_timeout(Duration::from_millis(interval));
                if stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                match cmd {
                    #[cfg(target_os = "android")]
                    Ok(Cmd::Denied) => {
                        error("Доступ к камере или демонстрации экрана не предоставлен".into())
                    }
                    Ok(Cmd::List(screen)) => {
                        let choices: Vec<_> = if screen {
                            match backend.screen_sources() {
                                Ok(s) => s
                                    .into_iter()
                                    .map(|x| (x.title, Source::Screen(x.id)))
                                    .collect(),
                                Err(e) => {
                                    error(e.to_string());
                                    continue;
                                }
                            }
                        } else {
                            backend
                                .cameras()
                                .into_iter()
                                .map(|c| (c.name, Source::Camera(c.id)))
                                .collect()
                        };
                        let mut state = view.lock().unwrap();
                        state.error = if choices.is_empty() {
                            "Источник не найден. Проверьте разрешения.".into()
                        } else {
                            String::new()
                        };
                        state.choices = choices;
                        ctx.request_repaint();
                    }
                    Ok(action @ (Cmd::Set(_) | Cmd::Flip)) => {
                        let src = if let Cmd::Set(src) = action {
                            src
                        } else {
                            let Some(Source::Camera(current)) = cap.as_ref().map(|c| &c.source)
                            else {
                                continue;
                            };
                            let cameras = backend.cameras();
                            let start = cameras
                                .iter()
                                .position(|c| c.id == *current)
                                .map_or(0, |i| i + 1);
                            let Some(next) = cameras
                                .iter()
                                .cycle()
                                .skip(start)
                                .take(cameras.len())
                                .find(|c| c.id != *current)
                            else {
                                error("Другой камеры нет".into());
                                continue;
                            };
                            Some(Source::Camera(next.id.clone()))
                        };
                        #[cfg(target_os = "android")]
                        if cap
                            .as_ref()
                            .is_some_and(|c| matches!(c.source, Source::Screen(_)))
                        {
                            crate::android::stop_projection();
                        }
                        cap = None;
                        {
                            let mut u = view.lock().unwrap();
                            u.showing = None;
                            u.images.remove(&n.device_id());
                            u.choices.clear();
                            u.error.clear();
                        }
                        if let Some(source) = src {
                            match open(&*backend, &source, n.data_saver()) {
                                Ok(c) => {
                                    view.lock().unwrap().showing =
                                        Some(matches!(c.source, Source::Screen(_)));
                                    cap = Some(c);
                                }
                                Err(e) => error(format!("Захват недоступен: {e}")),
                            }
                        }
                        ctx.request_repaint();
                    }
                    Ok(Cmd::Limit(weak)) => {
                        let limited = n.data_saver() || weak;
                        if let Some(c) = &mut cap
                            && c.limited != limited
                        {
                            let (_, _, fps, bps) =
                                quality(matches!(c.source, Source::Screen(_)), limited);
                            if c.encoder.set_rates(v::Rates::new(bps, fps)).is_ok() {
                                c.period = Duration::from_millis(900 / u64::from(fps));
                                c.limited = limited;
                            }
                        }
                    }
                    Ok(Cmd::Frame(f)) if f.kind == KEY_REQUEST => {
                        if let Some(c) = &mut cap {
                            c.force = true;
                        }
                    }
                    Ok(Cmd::Frame(f)) if matches!(f.kind, VIDEO_KEY | VIDEO_DELTA) => {
                        let key = f.kind == VIDEO_KEY;
                        if key {
                            if !valid_key(&f.data) {
                                continue;
                            }
                            if let std::collections::hash_map::Entry::Vacant(slot) =
                                decs.entry(f.from)
                            {
                                let Ok(d) = backend.decoder(
                                    v::DecoderConfig::new(v::VideoCodec::Vp8),
                                    v::no_wake(),
                                ) else {
                                    continue;
                                };
                                slot.insert(d);
                            }
                        }
                        let Some(dec) = decs.get_mut(&f.from) else {
                            let _ = n.call_send_if(id, KEY_REQUEST, &[]);
                            continue;
                        };
                        received.insert(f.from, Instant::now());
                        if dec
                            .submit(v::EncodedInput::new(
                                v::VideoCodec::Vp8,
                                f.data,
                                key,
                                v::now_us(),
                            ))
                            .is_err()
                        {
                            let _ = n.call_send_if(id, KEY_REQUEST, &[]);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => {}
                }
                decs.retain(|d, decoder| {
                    if received
                        .get(d)
                        .is_none_or(|t| t.elapsed() > Duration::from_secs(3))
                    {
                        view.lock().unwrap().images.remove(d);
                        ctx.request_repaint();
                        return false;
                    }
                    while let Some(out) = decoder.poll() {
                        match out {
                            Ok(frame) => {
                                let _ = display(&ctx, &view, *d, &frame);
                            }
                            Err(_) => {
                                let _ = n.call_send_if(id, KEY_REQUEST, &[]);
                                return false;
                            }
                        }
                    }
                    true
                });
                if let Some(c) = &mut cap {
                    if c.seen.elapsed() > Duration::from_secs(8) {
                        cap = None;
                        let mut ui = view.lock().unwrap();
                        ui.showing = None;
                        ui.images.remove(&n.device_id());
                        drop(ui);
                        error("Нет кадров от источника".into());
                        continue;
                    }
                    if let Some(frame) = c.input.try_recv() {
                        c.seen = Instant::now();
                        if c.last.elapsed() >= c.period {
                            c.last = Instant::now();
                            let opts = if c.force {
                                v::EncodeOptions::keyframe()
                            } else {
                                v::EncodeOptions::default()
                            };
                            if !n.call_media_ready(id) {
                                c.force = true;
                            } else if c.encoder.submit(&frame, opts).is_ok() {
                                c.force = false;
                            }
                            let _ = display(&ctx, &view, n.device_id(), &frame);
                        }
                    }
                    while let Some(packet) = c.encoder.poll() {
                        match packet {
                            Ok(f) => {
                                if n.call_send_if(
                                    id,
                                    if f.keyframe { VIDEO_KEY } else { VIDEO_DELTA },
                                    &f.data,
                                )
                                .is_err()
                                {
                                    c.force = true
                                }
                            }
                            Err(e) => {
                                error(format!("Ошибка кодирования видео: {e}"));
                                c.force = true
                            }
                        }
                    }
                }
            }
            #[cfg(target_os = "android")]
            crate::android::stop_projection();
        });
        this
    }
    pub fn command(&self, cmd: Cmd) {
        if self.tx.try_send(cmd).is_err() {
            self.view.lock().unwrap().error = "Видеоканал занят. Повторите действие".into();
        }
    }
}
fn valid_key(data: &[u8]) -> bool {
    if data.len() < 10 || data[0] & 1 != 0 || data[3..6] != [0x9d, 1, 0x2a] {
        return false;
    }
    let w = u16::from_le_bytes([data[6], data[7]]) & 0x3fff;
    let h = u16::from_le_bytes([data[8], data[9]]) & 0x3fff;
    (1..=4096).contains(&w) && (1..=4096).contains(&h) && u32::from(w) * u32::from(h) <= 8_294_400
}
#[test]
fn rejects_broken_frames() {
    assert!(!valid_key(&[]));
    assert!(valid_key(&[0, 0, 0, 157, 1, 42, 128, 2, 104, 1]));
    assert!(!valid_key(&[0, 0, 0, 157, 1, 42, 255, 255, 255, 255]));
}
#[cfg(all(test, windows))]
#[test]
fn vp8_round_trip_without_camera() {
    let backend = v::system(Default::default()).unwrap();
    let mut enc = backend
        .encoder(
            v::EncoderConfig::new(v::CodecConfig::Vp8, 160, 120, 15, 160000),
            v::no_wake(),
        )
        .unwrap();
    let mut dec = backend
        .decoder(v::DecoderConfig::new(v::VideoCodec::Vp8), v::no_wake())
        .unwrap();
    let input =
        v::VideoFrame::filled(v::PixelFormat::I420, 160, 120, [80, 90, 120], v::now_us()).unwrap();
    enc.submit(&input, v::EncodeOptions::keyframe()).unwrap();
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(8));
        if let Some(result) = enc.poll() {
            let f = result.unwrap();
            assert!(f.keyframe && valid_key(&f.data));
            dec.submit(v::EncodedInput::new(
                v::VideoCodec::Vp8,
                f.data,
                true,
                v::now_us(),
            ))
            .unwrap();
        }
        if let Some(result) = dec.poll() {
            let f = result.unwrap();
            assert_eq!((f.width, f.height), (160, 120));
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
}
