use crate::model::{Call, Id};
use anyhow::{Context, Result, bail};
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use mycel_core::{AUDIO, Node};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[path = "processing.rs"]
mod processing;
use processing::Processor;
pub use processing::{Noise, Tuning};

fn device_labels<T>(devices: impl Iterator<Item = (String, T)>) -> Vec<(String, T)> {
    let mut duplicates = HashMap::<String, usize>::new();
    devices
        .map(|(mut name, d)| {
            let n = duplicates.entry(name.clone()).or_default();
            *n += 1;
            if *n > 1 {
                name.push_str(&format!(" ({n})"));
            }
            (name, d)
        })
        .collect()
}
fn named_devices(input: bool) -> Vec<(String, Device)> {
    let h = cpal::default_host();
    let ds = if input {
        h.input_devices()
    } else {
        h.output_devices()
    };
    device_labels(
        ds.into_iter()
            .flatten()
            .filter_map(|d| Some((d.name().ok()?, d))),
    )
}
pub fn devices(input: bool) -> Vec<String> {
    named_devices(input)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}
fn device(input: bool, name: &str) -> Result<Device> {
    if name.is_empty() {
        let h = cpal::default_host();
        if input {
            h.default_input_device()
        } else {
            h.default_output_device()
        }
    } else {
        named_devices(input)
            .into_iter()
            .find(|(label, _)| label == name)
            .map(|p| p.1)
    }
    .context("Устройство отключено")
}
#[test]
fn same_name_devices_remain_selectable() {
    assert_eq!(
        device_labels([("USB".into(), 10), ("USB".into(), 20)].into_iter()),
        vec![("USB".into(), 10), ("USB (2)".into(), 20)]
    );
}
type Mixer = Arc<Mutex<HashMap<Id, VecDeque<f32>>>>;
#[derive(Default)]
pub struct State {
    pub muted: AtomicBool,
    capture_closed: AtomicBool,
    pub tuning: Mutex<Tuning>,
    pub holding: Mutex<Option<Instant>>,
    pub filter_error: Mutex<String>,
    pub weak_link: AtomicBool,
    render: Option<mpsc::SyncSender<[f32; 480]>>,
    echo: AtomicBool,
    pub waiting: AtomicBool,
    pub deaf: AtomicBool,
    pub stop: AtomicBool,
    pub heard: AtomicU64,
    pub error: Mutex<String>,
    mic_fault: AtomicBool,
    out_fault: AtomicBool,
    pub volumes: Mutex<HashMap<Id, u16>>,
    pub speaking: Mutex<HashMap<Id, Instant>>,
    pub remote_mics: Mutex<HashMap<Id, (Mic, Instant)>>,
    pub level: AtomicU64,
    pub gate_power: AtomicU32,
    pub missing_mic: AtomicBool,
    pub missing_output: AtomicBool,
    input_tick: AtomicU64,
    output_tick: AtomicU64,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mic {
    Muted,
    Missing,
}

// Older clients already ignore zero-length Opus packets. Keep the extra state in-band,
// never forward device names, and expire it if a peer leaves without sending End.
fn mic_packet(mic: Mic) -> [u8; 7] {
    [
        b'M',
        b'I',
        b'C',
        1,
        0,
        0,
        if mic == Mic::Muted { 1 } else { 2 },
    ]
}
fn remote_mic(packet: &[u8]) -> Option<Mic> {
    if packet == mic_packet(Mic::Muted) {
        Some(Mic::Muted)
    } else if packet == mic_packet(Mic::Missing) {
        Some(Mic::Missing)
    } else {
        None
    }
}
impl State {
    fn meter(&self, samples: &[f32]) {
        let power = samples.iter().map(|x| x * x).sum::<f32>() / samples.len().max(1) as f32;
        self.gate_power.store(power.to_bits(), Relaxed);
    }
    pub fn meter_db(&self) -> f32 {
        let power = f32::from_bits(self.gate_power.load(Relaxed));
        (10. * power.max(1e-10).log10()).clamp(-100., 0.)
    }
}

#[test]
fn meter_sees_quiet_sound_before_gate() {
    let s = State::default();
    assert_eq!(s.meter_db(), -100.);
    s.meter(&[0.001; 960]);
    assert!((s.meter_db() + 60.).abs() < 0.01);
    s.meter(&[0.1; 960]);
    assert!((s.meter_db() + 20.).abs() < 0.01);
}

fn level(samples: &[f32]) -> u64 {
    let v = (samples.iter().map(|x| x * x).sum::<f32>() / samples.len().max(1) as f32).sqrt();
    (v * 1000.).min(1000.) as u64
}
fn encoder() -> Result<opus::Encoder> {
    let mut enc = opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip)?;
    enc.set_bitrate(opus::Bitrate::Bits(28000))?;
    enc.set_complexity(6)?;
    enc.set_inband_fec(true)?;
    enc.set_packet_loss_perc(8)?;
    enc.set_dtx(true)?;
    Ok(enc)
}
fn capture<T: SizedSample>(
    d: &Device,
    c: &StreamConfig,
    tx: mpsc::SyncSender<[f32; 960]>,
    s: Arc<State>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let (channels, rate) = (c.channels as usize, c.sample_rate.0);
    let mut pcm = [0.; 960];
    let mut len = 0;
    let mut phase = 0;
    let err = s.clone();
    Ok(d.build_input_stream(
        c,
        move |buf: &[T], _| {
            s.input_tick.fetch_add(1, Relaxed);
            s.missing_mic.store(false, Relaxed);
            if s.muted.load(Relaxed) || s.capture_closed.load(Relaxed) {
                len = 0;
                return;
            }
            for frame in buf.chunks_exact(channels) {
                phase += 48000;
                while phase >= rate {
                    phase -= rate;
                    pcm[len] =
                        frame.iter().map(|x| x.to_sample::<f32>()).sum::<f32>() / channels as f32;
                    len += 1;
                    if len == 960 {
                        let _ = tx.try_send(pcm);
                        len = 0;
                    }
                }
            }
        },
        move |_| err.mic_fault.store(true, Relaxed),
        None,
    )?)
}
fn playback<T: SizedSample + FromSample<f32>>(
    d: &Device,
    c: &StreamConfig,
    mix: Mixer,
    s: Arc<State>,
    ring: bool,
) -> Result<Stream> {
    let (channels, rate) = (c.channels as usize, c.sample_rate.0);
    let err = s.clone();
    let mut phase = 0;
    let mut sample = 0f32;
    let mut tick = 0u32;
    // Mix 5 ms at a time instead of walking the participant map for every sample.
    let mut block = [0f32; 240];
    let mut cursor = block.len();
    let mut reference = [0.; 480];
    let mut at = 0;
    Ok(d.build_output_stream(
        c,
        move |buf: &mut [T], _| {
            s.output_tick.fetch_add(1, Relaxed);
            s.missing_output.store(false, Relaxed);
            let deaf = s.deaf.load(Relaxed);
            let reference_tx = s.render.as_ref().filter(|_| s.echo.load(Relaxed));
            let waiting = !ring && s.waiting.load(Relaxed);
            if !waiting && !ring {
                tick = 0;
            }
            for frame in buf.chunks_exact_mut(channels) {
                phase += 48000;
                while phase >= rate {
                    phase -= rate;
                    sample = if ring {
                        tick = (tick + 1) % 120000;
                        if tick < 32000 {
                            let t = tick as f32 * std::f32::consts::TAU / 48000.;
                            0.08 * ((t * 440.).sin() + (t * 480.).sin())
                        } else {
                            0.
                        }
                    } else {
                        if cursor == block.len() {
                            block.fill(0.);
                            if let Ok(mut queues) = mix.try_lock() {
                                for q in queues.values_mut() {
                                    for dst in block.iter_mut() {
                                        if let Some(v) = q.pop_front() {
                                            *dst += v;
                                        } else {
                                            break;
                                        }
                                    }
                                }
                            }
                            cursor = 0;
                        }
                        let v = block[cursor];
                        cursor += 1;
                        if deaf { 0. } else { v }
                    };
                    if waiting {
                        tick = (tick + 1) % 120000;
                        if tick < 8000 {
                            sample +=
                                0.08 * (std::f32::consts::TAU * 660. * tick as f32 / 48000.).sin();
                        }
                    }
                    if let Some(tx) = reference_tx {
                        reference[at] = sample.clamp(-1., 1.);
                        at += 1;
                        if at == reference.len() {
                            let _ = tx.try_send(reference);
                            at = 0;
                        }
                    }
                }
                frame.fill(T::from_sample(sample.clamp(-1., 1.)));
            }
        },
        move |_| err.out_fault.store(true, Relaxed),
        None,
    )?)
}
fn output(name: &str, mix: Mixer, s: Arc<State>, ring: bool) -> Result<Stream> {
    let d = device(false, name)?;
    let c = d.default_output_config()?;
    let stream = match c.sample_format() {
        SampleFormat::F32 => playback::<f32>(&d, &c.config(), mix, s, ring)?,
        SampleFormat::I32 => playback::<i32>(&d, &c.config(), mix, s, ring)?,
        SampleFormat::F64 => playback::<f64>(&d, &c.config(), mix, s, ring)?,
        SampleFormat::I16 => playback::<i16>(&d, &c.config(), mix, s, ring)?,
        SampleFormat::U16 => playback::<u16>(&d, &c.config(), mix, s, ring)?,
        _ => bail!("Неподдерживаемый формат динамиков"),
    };
    stream.play()?;
    Ok(stream)
}
/// The short confirmation used by 0.6.3. Never queue tones on fast sends.
pub fn sent_chime(name: String) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Relaxed) {
        return;
    }
    thread::spawn(move || {
        let mix = Mixer::default();
        let mut phase = 0.0_f32;
        let samples = (0..4320)
            .map(|i| {
                let t = i as f32 / 48000.;
                let hz = 540. * (760.0_f32 / 540.).powf((t / 0.07).min(1.));
                phase += std::f32::consts::TAU * hz / 48000.;
                let gain = if t < 0.009 {
                    t / 0.009
                } else {
                    (-54. * (t - 0.009)).exp()
                };
                phase.sin() * 0.08 * gain
            })
            .collect();
        mix.lock().unwrap().insert([0; 32], samples);
        if let Ok(_stream) = output(&name, mix, Arc::default(), false) {
            thread::sleep(Duration::from_millis(225));
        }
        BUSY.store(false, Relaxed);
    });
}
fn input(name: &str, tx: mpsc::SyncSender<[f32; 960]>, s: Arc<State>) -> Result<Stream> {
    let d = device(true, name)?;
    let c = d.default_input_config()?;
    let stream = match c.sample_format() {
        SampleFormat::F32 => capture::<f32>(&d, &c.config(), tx, s)?,
        SampleFormat::I32 => capture::<i32>(&d, &c.config(), tx, s)?,
        SampleFormat::F64 => capture::<f64>(&d, &c.config(), tx, s)?,
        SampleFormat::I16 => capture::<i16>(&d, &c.config(), tx, s)?,
        SampleFormat::U16 => capture::<u16>(&d, &c.config(), tx, s)?,
        _ => bail!("Неподдерживаемый формат микрофона"),
    };
    stream.play()?;
    Ok(stream)
}
fn call_input(name: &str, tx: mpsc::SyncSender<[f32; 960]>, s: Arc<State>) -> Result<Stream> {
    #[cfg(target_os = "android")]
    match crate::android::microphone_status() {
        1 => {}
        0 => bail!("Ожидание доступа к микрофону"),
        _ => bail!("Разрешите микрофон в Android"),
    }
    // The device test reports the full backend error. Keep the call banner short.
    input(name, tx, s).map_err(|_| anyhow::anyhow!("Микрофон недоступен"))
}

/// Short local check; no network, no recording and no audio sent to a call.
pub struct Test {
    pub state: Arc<State>,
    pub input: bool,
    pub done: Arc<AtomicBool>,
}
impl Drop for Test {
    fn drop(&mut self) {
        self.state.stop.store(true, Relaxed);
    }
}
impl Test {
    pub fn start(
        ctx: &eframe::egui::Context,
        name: String,
        microphone: bool,
        tuning: Tuning,
    ) -> Self {
        #[cfg(target_os = "android")]
        if microphone {
            crate::android::microphone();
        }
        let ctx = ctx.clone();
        let state = Arc::new(State::default());
        *state.tuning.lock().unwrap() = tuning;
        let done = Arc::new(AtomicBool::new(false));
        let this = Self {
            state: state.clone(),
            input: microphone,
            done: done.clone(),
        };
        thread::spawn(move || {
            let result = (|| -> Result<()> {
                if microphone {
                    #[cfg(target_os = "android")]
                    crate::android::wait_microphone(&state.stop)?;
                    let (tx, rx) = mpsc::sync_channel(4);
                    let _stream = input(&name, tx, state.clone())?;
                    let mut fx = Processor::default();
                    let start = Instant::now();
                    let mut last_update = Instant::now();
                    while start.elapsed() < Duration::from_secs(8) && !state.stop.load(Relaxed) {
                        let mut frame = rx
                            .recv_timeout(Duration::from_millis(600))
                            .context("Нет сигнала микрофона")?;
                        let current = *state.tuning.lock().unwrap();
                        fx.process(
                            Tuning {
                                echo: false,
                                ..current
                            },
                            &mut frame,
                        )?;
                        state.meter(&frame);
                        state.level.store(level(&frame), Relaxed);
                        if last_update.elapsed() >= Duration::from_millis(60) {
                            ctx.request_repaint();
                            last_update = Instant::now();
                        }
                    }
                } else {
                    let mix = Mixer::default();
                    let samples = (0..24000)
                        .map(|i| {
                            let t = i as f32 / 48000.;
                            0.075
                                * (tuning.output as f32 / 100.)
                                * (std::f32::consts::TAU * 520. * t).sin()
                                * (std::f32::consts::TAU * t).sin()
                        })
                        .collect();
                    mix.lock().unwrap().insert([0; 32], samples);
                    let _stream = output(&name, mix, state.clone(), false)?;
                    for _ in 0..34 {
                        if state.stop.load(Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                    ensure_output(&state)?;
                }
                Ok(())
            })();
            if let Err(e) = result {
                *state.error.lock().unwrap() = format!("{e:#}");
            }
            done.store(true, Relaxed);
            ctx.request_repaint();
        });
        this
    }
}
fn ensure_output(state: &State) -> Result<()> {
    if state.out_fault.load(Relaxed) || state.output_tick.load(Relaxed) == 0 {
        bail!("Нет звука на выбранном устройстве");
    }
    Ok(())
}

pub struct Audio {
    pub state: Arc<State>,
    pub since: Instant,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Audio {
    fn drop(&mut self) {
        self.state.stop.store(true, Relaxed);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
fn split(data: &[u8]) -> Option<(u32, &[u8], &[u8])> {
    let seq = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
    let size = u16::from_be_bytes(data.get(4..6)?.try_into().ok()?) as usize;
    if size == 0 || size > 1275 {
        return None;
    }
    let (one, prev) = data[6..].split_at_checked(size)?;
    Some((seq, one, prev))
}
pub struct Settings {
    pub mic: String,
    pub out: String,
    pub mute: bool,
    pub deaf: bool,
    pub tuning: Tuning,
}

impl Audio {
    pub fn start(
        ctx: eframe::egui::Context,
        call: Option<(Arc<Node>, Call)>,
        settings: Settings,
        seq: Arc<AtomicU64>,
        video: Option<mpsc::SyncSender<crate::video::Cmd>>,
    ) -> Self {
        #[cfg(target_os = "android")]
        if call.is_some() {
            crate::android::microphone();
        }
        let Settings {
            mic,
            out,
            mute,
            deaf,
            tuning,
        } = settings;
        let (render, reference) = mpsc::sync_channel(6);
        let state = Arc::new(State {
            // Callback liveness is tracked even when no samples may be sent.
            capture_closed: AtomicBool::new(true),
            tuning: Mutex::new(tuning),
            render: call.is_some().then_some(render),
            ..Default::default()
        });
        let s = state.clone();
        s.muted.store(mute, Relaxed);
        s.deaf.store(deaf, Relaxed);
        let since = Instant::now();
        let worker = thread::spawn(move || {
            let ring = call.is_none();
            let mix = Mixer::default();
            let mut frames = call.as_ref().map(|(n, _)| n.call_frames());
            let mut decoders = HashMap::new();
            let mut encoder = if !ring {
                match encoder() {
                    Ok(enc) => Some(enc),
                    Err(e) => {
                        *s.error.lock().unwrap() = e.to_string();
                        return;
                    }
                }
            } else {
                None
            };
            let (tx, rx) = mpsc::sync_channel(4);
            let (mut speaker, mut microphone) = (None, None);
            let mut sent_mic = None;
            let mut processing = Processor::default();
            let mut failed = None;
            let mut bitrate = 28;
            let mut weak_link = false;
            let me = call.as_ref().map(|(n, _)| n.account()).unwrap_or_default();
            let activity = |id: Id, level: u64| {
                if level < 12 {
                    return;
                }
                let mut speakers = s.speaking.lock().unwrap();
                let previous = speakers.insert(id, Instant::now());
                if previous.is_none_or(|t| t.elapsed() > Duration::from_millis(330)) {
                    ctx.request_repaint();
                }
            };
            let mut last = None;
            let mut connected = false;
            let mut check = Instant::now();
            while !s.stop.load(Relaxed) {
                if check <= Instant::now() {
                    let ticks = (s.input_tick.load(Relaxed), s.output_tick.load(Relaxed));
                    // A driver can open a stream successfully without ever delivering
                    // a callback. Only audio callbacks clear these fault indicators.
                    if s.mic_fault.swap(false, Relaxed) || last.is_some_and(|(i, _)| i == ticks.0) {
                        microphone = None;
                        s.missing_mic.store(!ring, Relaxed);
                        while rx.try_recv().is_ok() {}
                    }
                    if s.out_fault.swap(false, Relaxed) || last.is_some_and(|(_, o)| o == ticks.1) {
                        speaker = None;
                        s.missing_output.store(true, Relaxed);
                        mix.lock().unwrap().clear();
                    }
                    last = Some(ticks);
                    let mut errors = vec![];
                    if speaker.is_none() {
                        match output(&out, mix.clone(), s.clone(), ring).or_else(|e| {
                            // A disconnected headset must not silence an incoming call.
                            // Never redirect in-call voice or microphone to an unselected device.
                            if ring && !out.is_empty() {
                                output("", mix.clone(), s.clone(), true)
                            } else {
                                Err(e)
                            }
                        }) {
                            Ok(v) => speaker = Some(v),
                            Err(_) => errors.push("Нет звука".to_owned()),
                        }
                    }
                    if microphone.is_none() && !ring {
                        match call_input(&mic, tx.clone(), s.clone()) {
                            Ok(v) => microphone = Some(v),
                            Err(e) => errors.push(e.to_string()),
                        }
                    }
                    if speaker.is_none() {
                        s.missing_output.store(true, Relaxed);
                    }
                    if microphone.is_none() && !ring {
                        s.missing_mic.store(true, Relaxed);
                        s.gate_power.store(0, Relaxed);
                        s.level.store(0, Relaxed);
                    }
                    let mut current = s.error.lock().unwrap();
                    let next = errors.join(" · ");
                    if *current != next {
                        *current = next;
                        ctx.request_repaint();
                    }
                    drop(current);
                    check = Instant::now() + Duration::from_secs(2);
                }
                let Some((node, id)) = &call else {
                    thread::sleep(Duration::from_millis(40));
                    continue;
                };
                if node.call_id() != Some(*id) {
                    break;
                }
                let pcm = rx.recv_timeout(Duration::from_millis(10));
                if let Ok(frame) = &pcm {
                    s.level.store(level(frame), Relaxed);
                } else if s.muted.load(Relaxed) {
                    s.gate_power.store(0, Relaxed);
                    s.level.store(0, Relaxed);
                }
                if !node.call_media_ready(*id) {
                    if let Ok(frame) = &pcm {
                        s.meter(frame);
                    }
                    if connected {
                        connected = false;
                        s.echo.store(false, Relaxed);
                        s.capture_closed.store(true, Relaxed);
                        processing.reset();
                        let _ = encoder.as_mut().unwrap().reset_state();
                        sent_mic = None;
                        decoders.clear();
                        mix.lock().unwrap().clear();
                        s.remote_mics.lock().unwrap().clear();
                        s.speaking.lock().unwrap().clear();
                        while frames.as_mut().unwrap().try_recv().is_ok() {}
                    }
                    continue;
                }
                connected = true;
                let mut tuning = *s.tuning.lock().unwrap();
                let weak = s.weak_link.load(Relaxed);
                if weak != weak_link {
                    weak_link = weak;
                    let _ =
                        encoder
                            .as_mut()
                            .unwrap()
                            .set_packet_loss_perc(if weak { 18 } else { 8 });
                }
                if node.data_saver() || weak {
                    tuning.kbps = tuning.kbps.min(24);
                }
                if bitrate != tuning.kbps
                    && encoder
                        .as_mut()
                        .unwrap()
                        .set_bitrate(opus::Bitrate::Bits(tuning.kbps as i32 * 1000))
                        .is_ok()
                {
                    bitrate = tuning.kbps;
                }
                let mic = if s.muted.load(Relaxed) || !tuning.talking(&s) {
                    Some(Mic::Muted)
                } else if s.missing_mic.load(Relaxed) {
                    Some(Mic::Missing)
                } else {
                    None
                };
                s.echo.store(mic.is_none() && tuning.echo, Relaxed);
                // Do not feed queued samples, DSP history or Opus redundancy from
                // the previous talk spurt into a new one, even after a stalled device.
                let was_closed = s.capture_closed.swap(mic.is_some(), Relaxed);
                if was_closed != mic.is_some() {
                    while rx.try_recv().is_ok() {}
                    if !was_closed {
                        processing.reset();
                        let _ = encoder.as_mut().unwrap().reset_state();
                    }
                }
                if let Some(mic) = mic {
                    while reference.try_recv().is_ok() {}
                    if sent_mic.is_none_or(|(m, t): (Mic, Instant)| {
                        m != mic || t.elapsed() >= Duration::from_secs(2)
                    }) {
                        let _ = node.call_send_if(*id, AUDIO, &mic_packet(mic));
                        sent_mic = Some((mic, Instant::now()));
                    }
                    s.gate_power.store(0, Relaxed);
                    s.level.store(0, Relaxed);
                } else if !was_closed && let Ok(mut pcm) = pcm {
                    sent_mic = None;
                    while let Ok(block) = reference.try_recv() {
                        processing.render(&block);
                    }
                    if failed != Some(tuning) {
                        if let Err(e) = processing.process(tuning, &mut pcm) {
                            *s.filter_error.lock().unwrap() =
                                format!("Обработка звука отключена: {e}");
                            failed = Some(tuning);
                            processing = Processor::default();
                            ctx.request_repaint();
                        } else if failed.take().is_some() {
                            s.filter_error.lock().unwrap().clear();
                            ctx.request_repaint();
                        }
                    }
                    if failed.is_some() {
                        pcm.iter_mut()
                            .for_each(|x| *x = (*x * (tuning.input as f32 / 100.)).clamp(-1., 1.));
                    }
                    s.meter(&pcm);
                    processing.gate(tuning, &mut pcm);
                    let amplitude = level(&pcm);
                    s.level.store(amplitude, Relaxed);
                    activity(me, amplitude);
                    let mut packet = [0u8; 1281];
                    if let Ok(len) = encoder
                        .as_mut()
                        .unwrap()
                        .encode_float(&pcm, &mut packet[6..])
                        && len > 1
                    {
                        packet[..4]
                            .copy_from_slice(&(seq.fetch_add(1, Relaxed) as u32).to_be_bytes());
                        packet[4..6].copy_from_slice(&(len as u16).to_be_bytes());
                        if !s.muted.load(Relaxed) && !s.stop.load(Relaxed) && tuning.talking(&s) {
                            let _ = node.call_send_if(*id, AUDIO, &packet[..6 + len]);
                        }
                    }
                }
                let rx = frames.as_mut().unwrap();
                for _ in 0..64 {
                    let Ok(f) = rx.try_recv() else { break };
                    if f.kind != AUDIO {
                        if let Some(tx) = &video {
                            let _ = tx.try_send(crate::video::Cmd::Frame(f));
                        }
                        continue;
                    }
                    let (dec, order, account) = decoders.entry(f.from).or_insert_with(|| {
                        (
                            None::<opus::Decoder>,
                            Sequence::default(),
                            node.account_of(&f.from),
                        )
                    });
                    if let Some(mic) = remote_mic(&f.data) {
                        if s.remote_mics
                            .lock()
                            .unwrap()
                            .insert(*account, (mic, Instant::now()))
                            .is_none_or(|(old, _)| old != mic)
                        {
                            ctx.request_repaint();
                        }
                        continue;
                    }
                    let Some((num, cur, prev)) = split(&f.data) else {
                        continue;
                    };
                    let Some((gap, reset)) = order.accept(f.seq, num) else {
                        continue;
                    };
                    if reset || dec.is_none() {
                        *dec = opus::Decoder::new(48000, opus::Channels::Mono).ok();
                        mix.lock().unwrap().remove(&f.from);
                    }
                    let Some(dec) = dec else { continue };
                    if s.remote_mics.lock().unwrap().remove(account).is_some() {
                        ctx.request_repaint();
                    }
                    for (bytes, fec) in [
                        (
                            if gap == 2 {
                                if prev.is_empty() { cur } else { prev }
                            } else {
                                &[][..]
                            },
                            prev.is_empty(),
                        ),
                        (cur, false),
                    ] {
                        if bytes.is_empty() {
                            continue;
                        }
                        let mut pcm = [0.; 960];
                        if let Ok(len) = dec.decode_float(bytes, &mut pcm, fec) {
                            activity(*account, level(&pcm[..len]));
                            s.heard
                                .store(since.elapsed().as_millis() as u64 + 1, Relaxed);
                            let mut q = mix.lock().unwrap();
                            let q = q.entry(f.from).or_default();
                            if q.len() > 960 * 7 {
                                q.clear()
                            }
                            let gain = s
                                .volumes
                                .lock()
                                .unwrap()
                                .get(account)
                                .copied()
                                .unwrap_or(100) as f32
                                / 100.;
                            let gain = gain * tuning.output as f32 / 100.;
                            q.extend(pcm[..len].iter().map(|x| x * gain));
                        }
                    }
                }
            }
        });
        Self {
            state,
            since,
            worker: Some(worker),
        }
    }
}
#[test]
fn legacy_audio_packet() {
    assert_eq!(
        split(&[0, 0, 0, 7, 0, 2, 1, 2, 3]),
        Some((7, &[1, 2][..], &[3][..]))
    );
    assert!(split(&[0, 0, 0, 7, 0, 3, 1]).is_none());
}
#[derive(Default)]
struct Sequence {
    last: Option<(u64, u32)>,
    retired: Option<u64>,
}
impl Sequence {
    fn accept(&mut self, wire: u64, audio: u32) -> Option<(u32, bool)> {
        let mut result = (1, true);
        if let Some((old, num)) = self.last {
            let far = wire.abs_diff(old) > 1 << 32;
            if far {
                if self.retired.is_some_and(|s| wire.abs_diff(s) <= 1 << 32) {
                    return None;
                }
                self.retired = Some(old);
            } else if wire <= old {
                return None;
            } else if audio > num {
                result = (audio - num, false);
            }
        }
        self.last = Some((wire, audio));
        Some(result)
    }
}
#[test]
fn accepts_new_microphone_and_rejoin_but_not_delayed_audio() {
    let mut s = Sequence::default();
    assert_eq!(s.accept(41, 99), Some((1, true)));
    assert_eq!(s.accept(42, 0), Some((1, true)));
    assert_eq!(s.accept(41, 99), None);
    assert_eq!(s.accept(44, 2), Some((2, false)));
    assert_eq!(s.accept(1 << 50, 0), Some((1, true)));
    assert_eq!(s.accept(45, 3), None);
}
use ogg::writing::{
    PacketWriteEndInfo::{EndPage, EndStream, NormalPacket},
    PacketWriter,
};
use std::{io::Read, path::Path};
pub struct Recording {
    pub file: tempfile::NamedTempFile,
    pub duration: u32,
    pub wave: Vec<u8>,
}
type NoteResult = Result<Option<Recording>>;

fn waveform(levels: &[f32]) -> Vec<u8> {
    let max = levels.iter().copied().fold(0.005_f32, f32::max);
    levels
        .chunks(levels.len().div_ceil(64).max(1))
        .map(|chunk| {
            let v = chunk.iter().copied().fold(0.0_f32, f32::max);
            (255.0 * (v / max).sqrt()) as u8
        })
        .collect()
}
pub struct Playback {
    pub id: Id,
    pub position: AtomicU64,
    pub duration: AtomicU64,
    pub paused: AtomicBool,
    pub rate: AtomicU64,
    pub seek: AtomicU64,
    pub acknowledged: AtomicBool,
}
impl Playback {
    fn new(id: Id, pos: u64, rate: u64) -> Self {
        Self {
            id,
            position: AtomicU64::new(pos),
            duration: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            rate: AtomicU64::new(rate),
            seek: AtomicU64::new(pos),
            acknowledged: AtomicBool::new(false),
        }
    }
}

pub struct Note {
    pub player: Option<Arc<Playback>>,
    pub started: Instant,
    pub chat: Option<mycel_core::Chat>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<NoteResult>>,
}
impl Drop for Note {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
impl Note {
    pub fn record(chat: mycel_core::Chat, mic: String, folder: std::path::PathBuf) -> Self {
        #[cfg(target_os = "android")]
        crate::android::microphone();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let worker = thread::spawn(move || {
            let state = Arc::new(State::default());
            #[cfg(target_os = "android")]
            crate::android::wait_microphone(&flag)?;
            let (tx, rx) = mpsc::sync_channel(10);
            let _stream = input(&mic, tx, state.clone())?;
            let mut enc = opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip)?;
            enc.set_bitrate(opus::Bitrate::Bits(32000))?;
            let mut notes = Vec::new();
            let mut levels = Vec::new();
            while !flag.load(Relaxed) && notes.len() < 15000 {
                if state.mic_fault.load(Relaxed) {
                    bail!("Микрофон отключён")
                }
                let frame = rx
                    .recv_timeout(Duration::from_secs(2))
                    .context("Нет данных микрофона")?;
                let mut packet = [0u8; 1275];
                let n = enc.encode_float(&frame, &mut packet)?;
                levels.push((frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt());
                notes.push(packet[..n].to_vec());
            }
            if notes.len() < 12 {
                bail!("Запись слишком короткая")
            }
            std::fs::create_dir_all(&folder)?;
            let mut f = tempfile::Builder::new()
                .suffix(".ogg")
                .tempfile_in(folder)?;
            let len = notes.len() as u32 * 20;
            write_note(f.as_file_mut(), notes)?;
            Ok(Some(Recording {
                file: f,
                duration: len,
                wave: waveform(&levels),
            }))
        });
        Self {
            worker: Some(worker),
            started: Instant::now(),
            chat: Some(chat),
            player: None,
            stop,
        }
    }
    pub fn play(path: std::path::PathBuf, out: String, id: Id, position: u64, rate: u64) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let player = Arc::new(Playback::new(id, position, rate));
        let p = player.clone();
        let worker = thread::spawn(move || {
            // Index compressed packets, so seeking through a long note does not retain PCM.
            let mut index = Vec::new();
            let mut total = 0usize;
            packets(&path, |packet| {
                let len = opus::packet::get_nb_samples(packet, 48000)?;
                if len == 0 || total + len > 48000 * 3600 || index.len() >= 200000 {
                    bail!("Недопустимая длительность аудио");
                }
                index.push((total, packet.to_vec()));
                total += len;
                Ok(!flag.load(Relaxed))
            })?;
            if flag.load(Relaxed) {
                return Ok(None);
            }
            if index.is_empty() {
                bail!("Нет звука");
            }
            p.duration.store((total / 48) as u64, Relaxed);
            let mix = Mixer::default();
            let state = Arc::new(State::default());
            let _stream = output(&out, mix.clone(), state.clone(), false)?;
            let mut decoder = opus::Decoder::new(48000, opus::Channels::Mono)?;
            let mut pcm = [0.; 5760];
            let mut cursor = 0;
            let mut last_tick = (0, Instant::now());
            let mut buffer = Vec::new();
            let mut cut = 0;
            while !flag.load(Relaxed) {
                if state.out_fault.load(Relaxed) {
                    bail!("Пропал звук");
                }
                let seek = p.seek.swap(u64::MAX, Relaxed);
                if seek != u64::MAX {
                    let target = (seek.saturating_mul(48) as usize).min(total - 1);
                    cursor = index
                        .partition_point(|(start, _)| *start <= target)
                        .saturating_sub(1);
                    cut = target - index[cursor].0;
                    decoder.reset_state()?;
                    mix.lock().unwrap().clear();
                    buffer.clear();
                    last_tick.1 = Instant::now();
                    p.position.store((target / 48) as u64, Relaxed);
                }
                let tick = state.output_tick.load(Relaxed);
                if last_tick.0 != tick || p.paused.load(Relaxed) {
                    last_tick = (tick, Instant::now());
                }
                if last_tick.1.elapsed() > Duration::from_secs(3) {
                    bail!("Устройство вывода не отвечает");
                }
                let queued = mix.lock().unwrap().get(&[0; 32]).map_or(0, VecDeque::len);
                let rate = p.rate.load(Relaxed).clamp(100, 200) as usize;
                if p.paused.load(Relaxed) || queued > 4800 {
                    thread::sleep(Duration::from_millis(12));
                    continue;
                }
                if cursor >= index.len() {
                    if !buffer.is_empty() {
                        mix.lock()
                            .unwrap()
                            .entry([0; 32])
                            .or_default()
                            .extend(buffer.drain(..));
                        continue;
                    }
                    if queued == 0 {
                        break;
                    }
                    thread::sleep(Duration::from_millis(8));
                    continue;
                }
                let (start, packet) = &index[cursor];
                let len = decoder.decode_float(packet, &mut pcm, false)?;
                buffer.extend_from_slice(&pcm[cut.min(len)..len]);
                cut = 0;
                cursor += 1;
                let position =
                    (start + len).saturating_sub(buffer.len() + queued * rate / 100) / 48;
                p.position.store(position as u64, Relaxed);
                if rate == 100 {
                    mix.lock()
                        .unwrap()
                        .entry([0; 32])
                        .or_default()
                        .extend(buffer.drain(..));
                } else {
                    // Crossfade short grains, keeping the original pitch of the voice.
                    let hop = 960 * rate / 100;
                    while buffer.len() >= hop + 240 {
                        let mut block = [0.; 960];
                        block.copy_from_slice(&buffer[..960]);
                        for (i, s) in block[720..].iter_mut().enumerate() {
                            let t = i as f32 / 240.;
                            *s = *s * (1. - t) + buffer[hop - 240 + i] * t;
                        }
                        mix.lock()
                            .unwrap()
                            .entry([0; 32])
                            .or_default()
                            .extend(block);
                        buffer.drain(..hop);
                    }
                }
            }
            Ok(None)
        });
        Self {
            worker: Some(worker),
            started: Instant::now(),
            chat: None,
            player: Some(player),
            stop,
        }
    }
    pub fn approved(&self) -> bool {
        self.stop.load(Relaxed)
    }
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
    pub fn done(&self) -> bool {
        self.worker.as_ref().is_some_and(|h| h.is_finished())
    }
    pub fn finish(mut self) -> NoteResult {
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("Ошибка обработки звука"))?
    }
}
pub(crate) fn write_note(f: &mut std::fs::File, packets: Vec<Vec<u8>>) -> Result<()> {
    let mut w = PacketWriter::new(f);
    let mut head = b"OpusHead".to_vec();
    head.extend([1, 1, 0, 0]);
    head.extend(48000u32.to_le_bytes());
    head.extend([0, 0, 0]);
    w.write_packet(head, 1, EndPage, 0)?;
    let mut tags = b"OpusTags".to_vec();
    tags.extend(5u32.to_le_bytes());
    tags.extend(b"Mycel");
    tags.extend([0; 4]);
    w.write_packet(tags, 1, EndPage, 0)?;
    let total = packets.len();
    for (i, p) in packets.into_iter().enumerate() {
        w.write_packet(
            p,
            1,
            if i + 1 == total {
                EndStream
            } else {
                NormalPacket
            },
            (i + 1) as u64 * 960,
        )?;
    }
    Ok(())
}
pub fn decode_note(path: &Path) -> Result<Vec<f32>> {
    let mut dec = opus::Decoder::new(16000, opus::Channels::Mono)?;
    let mut frame = [0.; 1920];
    let mut pcm = Vec::new();
    packets(path, |pkt| {
        let n = dec.decode_float(pkt, &mut frame, false)?;
        if pcm.len() + n > 16000 * 600 {
            bail!("Для расшифровки выберите запись не длиннее 10 минут")
        }
        pcm.extend_from_slice(&frame[..n]);
        Ok(true)
    })?;
    if pcm.is_empty() {
        bail!("Запись пуста")
    }
    Ok(pcm)
}

pub(crate) fn packets(path: &Path, mut play: impl FnMut(&[u8]) -> Result<bool>) -> Result<()> {
    use std::io::Seek;
    let mut f = std::fs::File::open(path)?;
    if f.metadata()?.len() > 64 * 1024 * 1024 {
        bail!("Слишком большой аудиофайл")
    }
    let mut sig = [0; 4];
    f.read_exact(&mut sig)?;
    f.rewind()?;
    if &sig == b"OggS" {
        let mut r = ogg::reading::PacketReader::new(f);
        let header = r.read_packet_expected()?;
        if !header.data.starts_with(b"OpusHead") {
            bail!("Формат аудио не поддерживается")
        }
        while let Some(p) = r.read_packet()? {
            if !p.data.starts_with(b"OpusTags") && !play(&p.data)? {
                break;
            }
        }
    } else {
        let mut r = matroska_demuxer::MatroskaFile::open(f)?;
        let track = r
            .tracks()
            .iter()
            .find(|t| t.codec_id() == "A_OPUS")
            .context("Нет дорожки Opus")?
            .track_number()
            .get();
        let mut frame = matroska_demuxer::Frame::default();
        while r.next_frame(&mut frame)? {
            if frame.track == track && !play(&frame.data)? {
                break;
            }
        }
    }
    Ok(())
}
#[test]
fn recorded_opus_round_trip() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut enc = opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip).unwrap();
    let mut packet = [0; 1275];
    let len = enc.encode_float(&[0.01; 960], &mut packet).unwrap();
    write_note(file.as_file_mut(), vec![packet[..len].to_vec(); 24]).unwrap();
    let mut dec = opus::Decoder::new(48000, opus::Channels::Mono).unwrap();
    let mut count = 0;
    packets(file.path(), |p| {
        count += dec.decode_float(p, &mut [0.; 960], false)?;
        Ok(true)
    })
    .unwrap();
    assert_eq!(count, 24 * 960);
    assert_eq!(decode_note(file.path()).unwrap().len(), 24 * 320);
}

#[test]
fn muted_microphone_is_not_audio_and_dtx_saves_silence() {
    for mic in [Mic::Muted, Mic::Missing] {
        assert_eq!(remote_mic(&mic_packet(mic)), Some(mic));
        assert!(split(&mic_packet(mic)).is_none());
    }
    let mut enc = encoder().unwrap();
    let mut bytes = [0u8; 1275];
    let sent = (0..200)
        .filter(|_| enc.encode_float(&[0.; 960], &mut bytes).unwrap() > 1)
        .count();
    assert!(sent < 80, "silent datagrams: {sent}");
    assert!(sent > 0);
    assert!(level(&[0.03; 960]) > 12);
    assert!(enc.encode_float(&[0.2; 960], &mut bytes).unwrap() > 1);
}
