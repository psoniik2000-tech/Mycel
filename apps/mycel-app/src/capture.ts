// Mic/camera capture in the WebView (MediaRecorder → Opus/WebM). Calls (phase 6) reuse `openStream`.
import { invoke } from "@tauri-apps/api/core";

export const VOICE = { audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } };
export const CIRCLE = { ...VOICE, video: { width: 480, height: 480, aspectRatio: 1, facingMode: "user" } };

export function openStream(video: boolean): Promise<MediaStream> {
  return navigator.mediaDevices.getUserMedia(video ? CIRCLE : VOICE);
}

// `stream`: WebView capture (its level comes from it); `level`: the system recorder's peak, 0..1.
export type Recording = { stream?: MediaStream; level?: () => Promise<number>; mime: string; started: number; stop: () => Promise<Blob>; cancel: () => void | Promise<void> };

/** Android voice note by the system recorder (Rust `voice_*`, Voice.kt): starts in ~0.1 s, WebView capture takes up to 1 s. */
export async function recordNative(): Promise<Recording> {
  const mime = await invoke<string>("voice_start");
  return {
    mime,
    started: performance.now(),
    level: () => invoke<number>("voice_level").then((v) => Math.min(1, Math.sqrt(v / 32767) * 1.5)),
    stop: async () => new Blob([await invoke<ArrayBuffer>("voice_stop", { keep: true })], { type: mime }),
    cancel: () => invoke("voice_stop", { keep: false }).then(() => {}, () => {}),
  };
}

/** Starts recording: voice ~24 kbit/s mono Opus, or a 480×480 video note; `opening`: a stream already being opened. */
export async function record(video: boolean, opening = openStream(video)): Promise<Recording> {
  const stream = await opening;
  const mime = video ? "video/webm;codecs=vp8,opus" : "audio/webm;codecs=opus";
  const chunks: Blob[] = [];
  const end = () => stream.getTracks().forEach((t) => t.stop());
  let rec: MediaRecorder;
  let started: number;
  try {
    rec = new MediaRecorder(stream, {
      mimeType: mime,
      audioBitsPerSecond: 24000,
      ...(video ? { videoBitsPerSecond: 800_000 } : {}),
    });
    rec.ondataavailable = (e) => chunks.push(e.data);
    started = await new Promise<number>((done, fail) => {
      rec.onstart = () => done(performance.now());
      rec.onerror = fail;
      rec.start(250);
    });
  } catch (e) {
    end();
    throw e;
  }
  return {
    stream,
    mime,
    started,
    stop: () =>
      new Promise((done) => {
        rec.onstop = () => {
          end();
          done(new Blob(chunks, { type: mime }));
        };
        rec.stop();
      }),
    cancel: () => {
      rec.onstop = end;
      rec.stop();
    },
  };
}

/** 64 peak levels 0..255 of a recording (the voice message waveform). */
export async function analyzeVoice(blob: Blob): Promise<{ duration: number; wave: number[] } | undefined> {
  const ctx = new AudioContext();
  try {
    const audio = await ctx.decodeAudioData(await blob.arrayBuffer());
    const d = audio.getChannelData(0);
    const step = Math.max(1, Math.floor(d.length / 64));
    const peaks = Array.from({ length: 64 }, (_, i) => {
      let m = 0;
      for (let j = i * step; j < Math.min(d.length, (i + 1) * step); j++) m = Math.max(m, Math.abs(d[j]));
      return m;
    });
    const max = Math.max(...peaks, 1e-3);
    return { duration: Math.floor(audio.duration * 1000), wave: peaks.map((p) => Math.round((p / max) * 255)) };
  } catch {
    return undefined;
  } finally {
    ctx.close();
  }
}
