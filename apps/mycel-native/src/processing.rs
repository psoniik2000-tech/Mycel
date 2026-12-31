use super::State;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sonora::{AudioProcessing, StreamConfig, config};
use std::time::Duration;

#[cfg(any(windows, target_arch = "aarch64"))]
#[path = "gtcrn.rs"]
mod gtcrn;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Noise {
    Off,
    Light,
    Normal,
    #[cfg(any(windows, target_arch = "aarch64"))]
    Strong,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Tuning {
    pub input: u16,
    pub output: u16,
    pub threshold: i32,
    pub kbps: u32,
    pub noise: Noise,
    pub echo: bool,
    pub auto: bool,
    pub hold: bool,
    pub key: u8,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            input: 100,
            output: 100,
            threshold: -55,
            kbps: 28,
            noise: Noise::Normal,
            echo: true,
            auto: true,
            hold: false,
            key: b'V',
        }
    }
}

impl Tuning {
    pub fn from_local(n: &mycel_core::Node) -> Self {
        let mut v: Self = n
            .local_get("native-voice")
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        v.input = v.input.min(200);
        v.output = v.output.min(200);
        v.threshold = v.threshold.clamp(-100, 0);
        v.kbps = v.kbps.clamp(16, 128);
        if !v.key.is_ascii_uppercase() && !matches!(v.key, 4..=6 | 16..=18 | 32 | 112..=123) {
            v.key = b'V';
        }
        v
    }

    pub fn talking(self, s: &State) -> bool {
        if !self.hold
            || s.holding
                .lock()
                .unwrap()
                .is_some_and(|t| t.elapsed() < Duration::from_millis(230))
        {
            return true;
        }
        #[cfg(windows)]
        {
            // Read only the single key chosen in push-to-talk mode, while in a call.
            unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(self.key.into()) < 0
            }
        }
        #[cfg(not(windows))]
        false
    }
}

#[derive(Default)]
pub(super) struct Processor {
    config: Option<(bool, bool, Noise)>,
    apm: Option<AudioProcessing>,
    rn: Option<Box<nnnoiseless::DenoiseState<'static>>>,
    #[cfg(any(windows, target_arch = "aarch64"))]
    gt: Option<gtcrn::Gtcrn>,
    tail: u8,
}

impl Processor {
    pub fn reset(&mut self) {
        self.tail = 0;
        self.config = None;
        self.apm = None;
        self.rn = None;
        #[cfg(any(windows, target_arch = "aarch64"))]
        if let Some(gt) = &mut self.gt {
            gt.reset();
        }
    }

    pub fn configure(&mut self, v: Tuning) -> Result<()> {
        let key = (v.echo, v.auto, v.noise);
        if self.config == Some(key) {
            return Ok(());
        }
        if self.config.is_none_or(|old| old.2 != v.noise) {
            self.rn = (v.noise == Noise::Normal).then(nnnoiseless::DenoiseState::new);
            #[cfg(any(windows, target_arch = "aarch64"))]
            {
                if v.noise != Noise::Strong {
                    self.gt = None;
                } else if self.gt.is_none() {
                    self.gt = Some(gtcrn::Gtcrn::new()?);
                }
            }
        }
        self.apm = (v.echo || v.auto || v.noise == Noise::Light).then(|| {
            let config = sonora::Config {
                echo_canceller: v.echo.then(config::EchoCanceller::default),
                noise_suppression: (v.noise == Noise::Light)
                    .then(config::NoiseSuppression::default),
                gain_controller2: v.auto.then(|| config::GainController2 {
                    adaptive_digital: Some(config::AdaptiveDigital {
                        initial_gain_db: 4.,
                        max_gain_db: 20.,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            };
            AudioProcessing::builder()
                .config(config)
                .capture_config(StreamConfig::new(48000, 1))
                .render_config(StreamConfig::new(48000, 1))
                .build()
        });
        self.config = Some(key);
        self.tail = 0;
        Ok(())
    }

    // The render reference is the mixed 48 kHz mono output immediately before
    // conversion to the hardware sample rate, including mute and per-user gain.
    pub fn render(&mut self, block: &[f32; 480]) {
        if let Some(apm) = &mut self.apm {
            let _ = apm.process_render_f32(&[block], &mut [&mut [0.; 480]]);
        }
    }

    pub fn process(&mut self, v: Tuning, pcm: &mut [f32; 960]) -> Result<()> {
        self.configure(v)?;
        for chunk in pcm.as_chunks_mut::<480>().0 {
            if let Some(apm) = &mut self.apm {
                let mut out = [0.; 480];
                if v.echo {
                    apm.set_stream_delay_ms(30)?;
                }
                apm.process_capture_f32(&[chunk], &mut [&mut out])?;
                chunk.copy_from_slice(&out);
            }
            if let Some(rn) = &mut self.rn {
                let raw: [f32; 480] = std::array::from_fn(|i| chunk[i] * 32768.);
                rn.process_frame(chunk, &raw);
                chunk.iter_mut().for_each(|x| *x /= 32768.);
            }
        }
        #[cfg(any(windows, target_arch = "aarch64"))]
        if let Some(gt) = &mut self.gt {
            gt.process(pcm)?;
        }
        let gain = v.input as f32 * 0.01;
        for x in pcm.iter_mut() {
            *x = (*x * gain).clamp(-1., 1.);
        }
        Ok(())
    }

    pub fn gate(&mut self, v: Tuning, pcm: &mut [f32; 960]) {
        if v.hold {
            return;
        }
        let power = pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len() as f32;
        if power >= 10_f32.powf(v.threshold as f32 / 10.) {
            self.tail = 12;
        } else if self.tail > 0 {
            self.tail -= 1;
        } else {
            // Opus DTX still sends comfort-noise frames to keep liveness.
            pcm.fill(0.);
        }
    }
}

#[test]
fn gain_voice_activation_and_release() {
    let v = Tuning {
        input: 150,
        echo: false,
        auto: false,
        noise: Noise::Off,
        threshold: -35,
        ..Default::default()
    };
    let mut fx = Processor::default();
    let mut soft = [0.001; 960];
    fx.gate(v, &mut soft);
    assert_eq!(soft, [0.; 960]);
    let mut speech = [0.5; 960];
    fx.process(v, &mut speech).unwrap();
    fx.gate(v, &mut speech);
    assert_eq!(speech, [0.75; 960]);
    for _ in 0..12 {
        let mut tail = [0.001; 960];
        fx.gate(v, &mut tail);
        assert!(tail[0] > 0.);
    }
    let mut soft = [0.001; 960];
    fx.gate(v, &mut soft);
    assert_eq!(soft, [0.; 960]);
    let mut v = v;
    v.hold = true;
    fx.gate(v, &mut speech);
    assert_eq!(speech, [0.75; 960]);
}

#[test]
fn switches_echo_agc_and_denoising_on_live_pcm() {
    let mut fx = Processor::default();
    for noise in [Noise::Light, Noise::Normal, Noise::Off] {
        let v = Tuning {
            noise,
            ..Default::default()
        };
        fx.configure(v).unwrap();
        for _ in 0..5 {
            fx.render(&[0.01; 480]);
            fx.render(&[0.01; 480]);
            let mut pcm = [0.001; 960];
            fx.process(v, &mut pcm).unwrap();
            assert!(pcm.iter().all(|v| v.is_finite() && v.abs() <= 1.));
        }
    }
}
