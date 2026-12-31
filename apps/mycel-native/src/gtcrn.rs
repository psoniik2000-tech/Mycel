//! Streaming GTCRN. Keep the 16 kHz network, FFT plans and recurrent state on
//! the voice worker. The capture callback never waits for the denoiser.
use anyhow::Result;
use ort::{session::Session, value::TensorRef};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::{collections::VecDeque, f32::consts::PI, sync::Arc};

const HOP: usize = 256;
const N: usize = HOP * 2;

pub(super) struct Gtcrn {
    session: Session,
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    window: [f32; N],
    conv: Vec<f32>,
    tra: Vec<f32>,
    inter: Vec<f32>,
    history: [f32; N],
    overlap: [f32; HOP],
    phase: usize,
    output: VecDeque<f32>,
    // Low-pass before 3:1 decimation. Preserve the FIR history across frames.
    coeff: [f32; 31],
    tail: [f32; 31],
    prev: f32,
}

impl Gtcrn {
    pub fn new() -> Result<Self> {
        let session = Session::builder()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .with_intra_threads(1)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .commit_from_memory(include_bytes!("../assets/gtcrn/gtcrn_simple.onnx"))?;
        let mut planner = FftPlanner::new();
        let mut coeff = std::array::from_fn(|i| {
            let x = PI * (i as f32 - 15.);
            let sinc = if i == 15 { 0.30 } else { (x * 0.30).sin() / x };
            sinc * (0.5 - 0.5 * (2. * PI * i as f32 / 30.).cos())
        });
        let sum: f32 = coeff.iter().sum();
        coeff.iter_mut().for_each(|c| *c /= sum);
        Ok(Self {
            session,
            forward: planner.plan_fft_forward(N),
            inverse: planner.plan_fft_inverse(N),
            window: std::array::from_fn(|i| (PI * i as f32 / N as f32).sin()),
            conv: vec![0.; 2 * 16 * 16 * 33],
            tra: vec![0.; 2 * 3 * 16],
            inter: vec![0.; 2 * 33 * 16],
            history: [0.; N],
            overlap: [0.; HOP],
            phase: 0,
            // 320 new samples per Opus frame, 256 per GTCRN step.
            output: VecDeque::from(vec![0.; 192]),
            coeff,
            tail: [0.; 31],
            prev: 0.,
        })
    }

    // Clear the recurrent buffers without rebuilding the ONNX session on every press.
    pub fn reset(&mut self) {
        self.conv.fill(0.);
        self.tra.fill(0.);
        self.inter.fill(0.);
        self.history.fill(0.);
        self.overlap.fill(0.);
        self.phase = 0;
        self.output.clear();
        self.output.resize(192, 0.);
        self.tail.fill(0.);
        self.prev = 0.;
    }

    fn step(&mut self) -> Result<()> {
        let mut spectrum: [Complex32; N] =
            std::array::from_fn(|i| Complex32::new(self.history[i] * self.window[i], 0.));
        self.forward.process(&mut spectrum);
        let mut mix = [0.; 2 * (HOP + 1)];
        for (pair, z) in mix.as_chunks_mut::<2>().0.iter_mut().zip(&spectrum) {
            pair.copy_from_slice(&[z.re, z.im]);
        }
        let result = self.session.run(ort::inputs![
            TensorRef::from_array_view(([1, HOP + 1, 1, 2], &mix[..]))?,
            TensorRef::from_array_view(([2, 1, 16, 16, 33], &self.conv[..]))?,
            TensorRef::from_array_view(([2, 3, 1, 1, 16], &self.tra[..]))?,
            TensorRef::from_array_view(([2, 1, 33, 16], &self.inter[..]))?,
        ])?;
        for (i, dst) in [&mut self.conv, &mut self.tra, &mut self.inter]
            .into_iter()
            .enumerate()
        {
            dst.copy_from_slice(result[i + 1].try_extract_tensor::<f32>()?.1);
        }
        for (i, pair) in result[0]
            .try_extract_tensor::<f32>()?
            .1
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
        {
            let z = Complex32::new(pair[0], pair[1]);
            spectrum[i] = z;
            if i > 0 && i < HOP {
                spectrum[N - i] = z.conj();
            }
        }
        self.inverse.process(&mut spectrum);
        for i in 0..HOP {
            self.output
                .push_back(self.overlap[i] + spectrum[i].re * self.window[i] / N as f32);
            self.overlap[i] = spectrum[HOP + i].re * self.window[HOP + i] / N as f32;
        }
        self.history.copy_within(HOP.., 0);
        Ok(())
    }

    pub fn process(&mut self, pcm: &mut [f32; 960]) -> Result<()> {
        for samples in pcm.as_chunks::<3>().0 {
            self.tail.copy_within(3.., 0);
            self.tail[28..].copy_from_slice(samples);
            self.history[HOP + self.phase] =
                self.tail.iter().zip(self.coeff).map(|(x, c)| x * c).sum();
            self.phase += 1;
            if self.phase == HOP {
                self.phase = 0;
                self.step()?;
            }
        }
        for trio in pcm.as_chunks_mut::<3>().0 {
            let sample = self.output.pop_front().unwrap_or_default();
            let delta = (sample - self.prev) / 3.;
            trio.copy_from_slice(&[self.prev + delta, sample - delta, sample]);
            self.prev = sample;
        }
        Ok(())
    }
}

#[test]
fn continuous_stream_uses_bounded_history() {
    let mut filter = Gtcrn::new().unwrap();
    let mut peak = 0_f32;
    for frame in 0..20 {
        let mut x = std::array::from_fn(|i| 0.12 * (0.037 * (frame * 960 + i) as f32).sin());
        filter.process(&mut x).unwrap();
        assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.));
        peak = x.into_iter().map(f32::abs).fold(peak, f32::max);
        assert!(filter.output.len() < HOP);
    }
    assert!(peak > 1e-6);
    filter.reset();
    for _ in 0..3 {
        let mut silence = [0.; 960];
        filter.process(&mut silence).unwrap();
        assert!(silence.iter().all(|v| v.abs() < 1e-7));
    }
}
