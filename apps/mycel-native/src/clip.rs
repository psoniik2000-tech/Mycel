//! Short camera messages use the same VP8/Opus WebM tracks as Mycel 0.6.
use super::*;
use crate::{model::attachments, voice};
use anyhow::{bail, ensure};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
use webm_iterable::{
    WebmWriter,
    matroska_spec::{Master, MatroskaSpec},
};

fn mux(
    file: &mut std::fs::File,
    audio: &Path,
    frames: Vec<(u64, v::EncodedFrame)>,
    duration: u32,
) -> Result<()> {
    use MatroskaSpec::*;
    let first = frames.first().context("Камера не передала кадры")?;
    ensure!(
        first.1.keyframe && valid_key(&first.1.data),
        "Не удалось начать запись видео"
    );
    let mut opus = b"OpusHead".to_vec();
    opus.extend_from_slice(&[1, 1, 56, 1, 128, 187, 0, 0, 0, 0, 0]);
    let mut w = WebmWriter::new(file);
    w.write(&Ebml(Master::Full(vec![
        EbmlVersion(1),
        EbmlReadVersion(1),
        EbmlMaxIdLength(4),
        EbmlMaxSizeLength(8),
        DocType("webm".into()),
        DocTypeVersion(4),
        DocTypeReadVersion(2),
    ])))?;
    w.write(&Segment(Master::Start))?;
    w.write(&Info(Master::Full(vec![
        TimestampScale(1_000_000),
        Duration(duration as f64),
        MuxingApp("Mycel".into()),
        WritingApp("Mycel".into()),
    ])))?;
    w.write(&Tracks(Master::Full(vec![
        TrackEntry(Master::Full(vec![
            TrackNumber(1),
            TrackUID(1),
            TrackType(1),
            DefaultDuration(66_666_667),
            FlagLacing(0),
            CodecID("V_VP8".into()),
            Video(Master::Full(vec![
                PixelWidth(first.1.width.into()),
                PixelHeight(first.1.height.into()),
            ])),
        ])),
        TrackEntry(Master::Full(vec![
            TrackNumber(2),
            TrackUID(2),
            TrackType(2),
            DefaultDuration(20_000_000),
            FlagLacing(0),
            CodecID("A_OPUS".into()),
            CodecPrivate(opus),
            CodecDelay(6_500_000),
            SeekPreRoll(80_000_000),
            Audio(Master::Full(vec![SamplingFrequency(48000.), Channels(1)])),
        ])),
    ])))?;
    let mut packets: Vec<(u64, u8, bool, Vec<u8>)> = frames
        .into_iter()
        .map(|(ms, f)| (ms, 1, f.keyframe, f.data.to_vec()))
        .collect();
    let mut samples = 0;
    voice::packets(audio, |bytes| {
        packets.push((samples / 48, 2, true, bytes.to_owned()));
        samples += opus::packet::get_nb_samples(bytes, 48000)? as u64;
        Ok(true)
    })?;
    packets.sort_by_key(|(ms, track, ..)| (*ms, *track));
    let mut origin = None;
    for (ms, track, key, bytes) in packets {
        if origin.is_none_or(|t| ms - t > 5000 || (track == 1 && key && ms > t)) {
            if origin.is_some() {
                w.write(&Cluster(Master::End))?;
            }
            origin = Some(ms);
            w.write(&Cluster(Master::Start))?;
            w.write(&Timestamp(ms))?;
        }
        let mut block = Vec::with_capacity(bytes.len() + 4);
        block.push(0x80 | track);
        block.extend_from_slice(&((ms - origin.unwrap()) as i16).to_be_bytes());
        block.push(if key { 0x80 } else { 0 });
        block.extend_from_slice(&bytes);
        w.write(&SimpleBlock(block))?;
    }
    w.write(&Cluster(Master::End))?;
    w.write(&Segment(Master::End))?;
    w.into_inner()?;
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn webm_round_trip() {
    let mut audio = tempfile::Builder::new().suffix(".ogg").tempfile().unwrap();
    let mut opus =
        opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip).unwrap();
    let packets = (0..60)
        .map(|_| opus.encode_vec_float(&[0.0; 960], 1000).unwrap())
        .collect();
    voice::write_note(audio.as_file_mut(), packets).unwrap();
    let backend = v::system(Default::default()).unwrap();
    let mut encoder = backend
        .encoder(
            v::EncoderConfig::new(v::CodecConfig::Vp8, 160, 120, 15, 160000),
            v::no_wake(),
        )
        .unwrap();
    let mut frames = vec![];
    for i in 0..15u64 {
        let frame =
            v::VideoFrame::filled(v::PixelFormat::I420, 160, 120, [80, 90, 120], v::now_us())
                .unwrap();
        encoder
            .submit(
                &frame,
                if i == 0 {
                    v::EncodeOptions::keyframe()
                } else {
                    Default::default()
                },
            )
            .unwrap();
        let start = Instant::now();
        loop {
            if let Some(result) = encoder.poll() {
                frames.push((i * 67, result.unwrap()));
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(8));
            thread::sleep(Duration::from_millis(5));
        }
    }
    let mut out = tempfile::Builder::new().suffix(".webm").tempfile().unwrap();
    mux(out.as_file_mut(), audio.path(), frames, 1200).unwrap();
    let mut file =
        matroska_demuxer::MatroskaFile::open(std::fs::File::open(out.path()).unwrap()).unwrap();
    let mut frame = matroska_demuxer::Frame::default();
    let mut counts = [0usize, 0];
    while file.next_frame(&mut frame).unwrap() {
        counts[(frame.track - 1) as usize] += 1;
    }
    assert_eq!(counts, [15, 60]);
    assert!(voice::decode_note(out.path()).unwrap().len() > 18000);
    if let Some(dir) = std::env::var_os("MYCEL_PREVIEW_DIR") {
        std::fs::copy(out.path(), PathBuf::from(dir).join("test-video-note.webm")).unwrap();
    }
}

type Output = Result<Option<attachments::Source>>;
#[derive(Default)]
pub struct Preview {
    pub choices: Vec<(String, String)>,
    pub started: Option<Instant>,
    pub ready: bool,
}
pub struct Clip {
    pub chat: Option<mycel_core::Chat>,
    pub state: Arc<Mutex<Preview>>,
    pub view: Arc<Mutex<View>>,
    pub tx: mpsc::SyncSender<Cmd>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<Output>>,
    pub player: Option<Arc<voice::Playback>>,
}
impl Drop for Clip {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
impl Clip {
    pub fn record(
        ctx: &egui::Context,
        chat: mycel_core::Chat,
        mic: String,
        folder: PathBuf,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(Preview::default()));
        let view = Arc::new(Mutex::new(View::default()));
        let (tx, rx) = mpsc::sync_channel(4);
        let mut this = Self {
            chat: Some(chat),
            tx: tx.clone(),
            state: state.clone(),
            view: view.clone(),
            stop: stop.clone(),
            worker: None,
            player: None,
        };
        let ctx = ctx.clone();
        this.worker = Some(thread::spawn(move || {
            let backend = backend()?;
            let start = Instant::now();
            let camera = loop {
                if stop.load(Relaxed) {
                    return Ok(None);
                }
                if start.elapsed() > Duration::from_secs(90) {
                    bail!("Проверьте разрешение на использование камеры и микрофона");
                }
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(Cmd::List(false)) => {
                        let mut s = state.lock().unwrap();
                        s.choices = backend
                            .cameras()
                            .into_iter()
                            .map(|camera| (camera.name, camera.id))
                            .collect();
                        ensure!(!s.choices.is_empty(), "Камера не найдена или нет доступа");
                        ctx.request_repaint();
                    }
                    Ok(Cmd::Set(Some(Source::Camera(id)))) => break id,
                    #[cfg(target_os = "android")]
                    Ok(Cmd::Denied) => anyhow::bail!("Разрешите доступ к камере и микрофону"),
                    Ok(Cmd::Set(None)) => {
                        bail!("Нет разрешения на использование камеры или микрофона")
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
                    _ => {}
                }
            };
            let mut capture = open(&*backend, &Source::Camera(camera), false)?;
            let wait = Instant::now();
            let first = loop {
                if stop.load(Relaxed) {
                    return Ok(None);
                }
                if let Some(frame) = capture.input.try_recv() {
                    break frame;
                }
                ensure!(
                    wait.elapsed() < Duration::from_secs(9),
                    "Камера не передала кадры"
                );
                thread::sleep(Duration::from_millis(10));
            };
            let audio = voice::Note::record(chat, mic, folder.clone());
            let started = Instant::now();
            let mut next = Some(first);
            let mut stamps = std::collections::VecDeque::new();
            let mut frames = vec![];
            let mut last = None;
            let mut total = 0usize;
            state.lock().unwrap().started = Some(started);
            loop {
                if audio.done() {
                    audio.finish()?;
                    bail!("Микрофон остановлен");
                }
                if stop.load(Relaxed) || started.elapsed() > Duration::from_secs(60) {
                    break;
                }
                if let Some(frame) = next.take().or_else(|| capture.input.try_recv())
                    && last.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(60))
                {
                    let opts = if last.is_none() {
                        v::EncodeOptions::keyframe()
                    } else {
                        Default::default()
                    };
                    let t = started.elapsed().as_millis() as u64;
                    if capture.encoder.submit(&frame, opts).is_ok() {
                        stamps.push_back(t);
                        last = Some(Instant::now());
                        display(&ctx, &view, [0; 32], &frame)?;
                    }
                }
                while let Some(encoded) = capture.encoder.poll() {
                    let packet = encoded?;
                    let t = stamps
                        .pop_front()
                        .unwrap_or_else(|| started.elapsed().as_millis() as u64);
                    total += packet.data.len();
                    ensure!(total <= 24 << 20, "Достигнут предел размера видеосообщения");
                    frames.push((t, packet));
                }
                ensure!(
                    last.unwrap_or(started).elapsed() < Duration::from_secs(4),
                    "Камера отключена"
                );
                thread::sleep(Duration::from_millis(10));
            }
            audio.stop();
            drop(capture);
            let recording = audio.finish()?.context("Не удалось записать звук")?;
            ensure!(recording.duration >= 500, "Запись слишком короткая");
            let mut file = tempfile::Builder::new()
                .prefix("clip-")
                .suffix(".webm")
                .tempfile_in(folder)?;
            mux(
                file.as_file_mut(),
                recording.file.path(),
                frames,
                recording.duration,
            )?;
            let mut src = attachments::Source::temporary(file.into_temp_path());
            src.video_note = Some(recording.duration);
            Ok(Some(src))
        }));
        #[cfg(target_os = "android")]
        crate::android::request_clip(tx);
        #[cfg(not(target_os = "android"))]
        let _ = tx.send(Cmd::List(false));
        this
    }

    pub fn play(ctx: &egui::Context, id: Id, src: PathBuf, out: String) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(Preview::default()));
        let view = Arc::new(Mutex::new(View::default()));
        let (tx, _) = mpsc::sync_channel(1);
        let note = voice::Note::play(src.clone(), out, id, 0, 100);
        let player = note.player.clone().unwrap();
        let mut this = Self {
            chat: None,
            tx,
            state: state.clone(),
            view: view.clone(),
            stop: stop.clone(),
            worker: None,
            player: Some(player.clone()),
        };
        let ctx = ctx.clone();
        this.worker = Some(thread::spawn(move || {
            let backend = backend()?;
            let mut decoder =
                backend.decoder(v::DecoderConfig::new(v::VideoCodec::Vp8), v::no_wake())?;
            let mut file = matroska_demuxer::MatroskaFile::open(std::fs::File::open(src)?)?;
            let track = file
                .tracks()
                .iter()
                .find(|t| t.codec_id() == "V_VP8")
                .context("Нет видеодорожки VP8")?
                .track_number()
                .get();
            let scale = file.info().timestamp_scale().get();
            let mut packet = matroska_demuxer::Frame::default();
            let mut next = None;
            let mut end = false;
            let mut key = false;
            while !stop.load(Relaxed) && !note.done() {
                if next.is_none() && !end {
                    loop {
                        if !file.next_frame(&mut packet)? {
                            end = true;
                            break;
                        }
                        if packet.track == track {
                            next = Some(packet.timestamp.saturating_mul(scale) / 1_000_000);
                            break;
                        }
                    }
                }
                let pos = player.position.load(Relaxed);
                if next.is_some_and(|t| t <= pos + 30) {
                    next = None;
                    let data = std::mem::take(&mut packet.data);
                    ensure!(
                        !data.is_empty() && data.len() <= 4 << 20,
                        "Некорректный видеокадр"
                    );
                    let first = data[0] & 1 == 0;
                    if first {
                        ensure!(valid_key(&data), "Недопустимый размер видео");
                        key = true;
                    }
                    if key {
                        decoder.submit(v::EncodedInput::new(
                            v::VideoCodec::Vp8,
                            data,
                            first,
                            v::now_us(),
                        ))?;
                    }
                }
                while let Some(out) = decoder.poll() {
                    let frame = out?;
                    display(&ctx, &view, [0; 32], &frame)?;
                    state.lock().unwrap().ready = true;
                }
                thread::sleep(Duration::from_millis(if player.paused.load(Relaxed) {
                    70
                } else {
                    9
                }));
            }
            if note.done() {
                note.finish()?;
            }
            Ok(None)
        }));
        this
    }
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
    pub fn done(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.is_finished())
    }
    pub fn finish(mut self) -> Output {
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("Ошибка обработки видео"))?
    }
}
