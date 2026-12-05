// Call media in the WebView (§9): getUserMedia (echo/noise suppression) → WebCodecs Opus/VP8 → Rust
// (encrypts, sends over `mycel/call/1`); incoming frames → decoders → speakers / a canvas per peer.
// Chromium already ships AEC, AGC and both codecs, so Rust needs no audio/video stack; noise is removed by
// a neural net (RNNoise, or the stronger GTCRN) in an AudioWorklet, like Discord's Krisp.
import { GtcrnWorkletNode, loadGtcrn, loadRnnoise, RnnoiseWorkletNode } from "@sapphi-red/web-noise-suppressor";
import gtcrnWasm from "@sapphi-red/web-noise-suppressor/gtcrn.wasm?url";
import gtcrnWorklet from "@sapphi-red/web-noise-suppressor/gtcrnWorklet.js?url";
import rnnoiseWasm from "@sapphi-red/web-noise-suppressor/rnnoise.wasm?url";
import rnnoiseSimd from "@sapphi-red/web-noise-suppressor/rnnoise_simd.wasm?url";
import rnnoiseWorklet from "@sapphi-red/web-noise-suppressor/rnnoiseWorklet.js?url";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";
import { Accessor, createSignal, Setter } from "solid-js";

const AUDIO = 0, VIDEO_KEY = 1, VIDEO_DELTA = 2, KEY_REQUEST = 3;
const KEY_EVERY = 48; // frames (~2 s): late joiners and dropped frames recover by the next key frame
const FRAME_US = 20_000; // one Opus frame
const HANGOVER = 400; // ms the voice gate stays open after the level drops
const MAX_AUDIO_QUEUE = 12;
const MAX_AUDIO_SEND_QUEUE = 6;
const AUDIO_REORDER_MS = 25;
const AUDIO_BUFFER = 0.1; // seconds reserved for network and WebView scheduling jitter
const AUDIO_FADE = 0.003; // seconds at the edges of an interrupted stream

// MediaStreamTrackProcessor is Chromium-only (WebView2), not in TS's DOM lib.
const Processor = (globalThis as any).MediaStreamTrackProcessor;
const frames = <T>(track: MediaStreamTrack, maxBufferSize?: number): ReadableStreamDefaultReader<T> =>
  new Processor({ track, maxBufferSize }).readable.getReader();

const send = (kind: number, data: Uint8Array) => invoke("call_send", data, { headers: { kind: String(kind) } }).catch(() => {});
const bytes = (c: EncodedAudioChunk | EncodedVideoChunk) => {
  const b = new Uint8Array(c.byteLength);
  c.copyTo(b);
  return b;
};

/** "Voice & video" settings (Settings tab); saved locally, applied to a running call at once. */
export type Voice = {
  mic: string; out: string; cam: string; // deviceId, "" = system default
  inVol: number; outVol: number; // %, 0..200
  mode: "vad" | "ptt";
  threshold: number; // dB, -100..0: voice activation opens above it
  pttKey: string; // KeyboardEvent.code
  ns: "off" | "normal" | "strong"; // noise suppression: none / RNNoise / GTCRN
  aec: boolean; agc: boolean;
  kbps: number; // Opus bitrate, 16..128
};
const DEFAULT: Voice = { mic: "", out: "", cam: "", inVol: 100, outVol: 100, mode: "vad", threshold: -55, pttKey: "KeyV", ns: "normal", aec: true, agc: true, kbps: 64 };
export function loadVoice(): Voice {
  try {
    const v = { ...DEFAULT, ...JSON.parse(localStorage.getItem("voice") ?? "{}") };
    if (typeof v.ns === "boolean") v.ns = v.ns ? "normal" : "off"; // saved by older versions
    return v;
  } catch {
    return { ...DEFAULT };
  }
}
let current: CallMedia | undefined;
export function saveVoice(v: Voice) {
  localStorage.setItem("voice", JSON.stringify(v));
  current?.apply(v);
}

/** Speakers with the chosen device and volume. */
export function speakers(ctx: AudioContext, v: Voice): GainNode {
  const g = ctx.createGain();
  g.gain.value = v.outVol / 100;
  g.connect(ctx.destination);
  (ctx as any).setSinkId?.(v.out).catch(() => {});
  return g;
}

// Opus tuned for speech; phones get a lighter encoder.
const opus = (kbps: number): AudioEncoderConfig => ({
  codec: "opus", sampleRate: 48000, numberOfChannels: 1, bitrate: kbps * 1000,
  opus: { complexity: /Android/i.test(navigator.userAgent) ? 7 : 10, frameDuration: FRAME_US, application: "voip", signal: "voice" } as OpusEncoderConfig,
});

type Denoiser = AudioWorkletNode & { destroy(): void };
const wasm: Partial<Record<Voice["ns"], Promise<ArrayBuffer>>> = {};
async function denoiser(ctx: AudioContext, level: "normal" | "strong"): Promise<Denoiser> {
  const strong = level === "strong";
  const bin = (wasm[level] ??= strong ? loadGtcrn({ url: gtcrnWasm }) : loadRnnoise({ url: rnnoiseWasm, simdUrl: rnnoiseSimd }));
  await ctx.audioWorklet.addModule(strong ? gtcrnWorklet : rnnoiseWorklet);
  const opts = { maxChannels: 1, wasmBinary: await bin };
  return strong ? new GtcrnWorkletNode(ctx, opts) : new RnnoiseWorkletNode(ctx, opts);
}

/** Microphone → noise suppression → input gain → level meter. Reopened on device / processing changes. */
export class Mic {
  gain: GainNode;
  private an: AnalyserNode;
  private buf = new Float32Array(1024);
  private raw?: MediaStream;
  private src?: MediaStreamAudioSourceNode;
  private ns?: Denoiser;
  constructor(private ctx: AudioContext) {
    this.gain = ctx.createGain();
    this.an = ctx.createAnalyser();
    this.an.fftSize = 1024;
    this.gain.connect(this.an);
  }
  async open(v: Voice) {
    // The net gets the raw signal; Chromium's own suppressor only if it failed to load.
    const ns = v.ns === "off" ? undefined : await denoiser(this.ctx, v.ns).catch((e) => void console.warn("denoiser", e));
    const s = await navigator.mediaDevices.getUserMedia({
      audio: { deviceId: v.mic || undefined, channelCount: 1, sampleRate: 48000, echoCancellation: v.aec, noiseSuppression: v.ns !== "off" && !ns, autoGainControl: v.agc },
    }).catch((e) => (ns?.destroy(), Promise.reject(e)));
    this.close();
    this.raw = s;
    this.ns = ns;
    this.src = this.ctx.createMediaStreamSource(s);
    if (ns) this.src.connect(ns).connect(this.gain);
    else this.src.connect(this.gain);
    this.gain.gain.value = v.inVol / 100;
  }
  /** Current level, dB (-100..0). */
  level(): number {
    this.an.getFloatTimeDomainData(this.buf);
    let sum = 0;
    for (const x of this.buf) sum += x * x;
    return Math.max(-100, 10 * Math.log10(sum / this.buf.length + 1e-12));
  }
  close() {
    this.src?.disconnect();
    this.ns?.disconnect();
    this.ns?.destroy();
    this.raw?.getTracks().forEach((t) => t.stop());
  }
}

/** Connection quality to a participant (the signal icon). */
export type Net = { rtt: number; loss: number; kbps: number; relay: boolean };
export type Peer = { id: string; account: Accessor<string | undefined>; canvas: HTMLCanvasElement; videoAt: number; talkAt: number; net: Accessor<Net | undefined> };

/** A getUserMedia / encoder failure in words; no camera at all is not an error, the call goes on by voice. */
export const camError = (e: unknown) => {
  const n = (e as DOMException)?.name;
  if (n === "NotFoundError" || n === "OverconstrainedError" || n === "NotReadableError") return "Камера не найдена — звонок продолжается голосом";
  if (n === "NotAllowedError") return "Нет доступа к камере — разрешите его в настройках";
  return "Камера не включилась: " + ((e as Error)?.message ?? String(e));
};

type Rx = Peer & {
  setNet: Setter<Net | undefined>;
  setAccount: Setter<string | undefined>;
  adec: AudioDecoder;
  audioOut: GainNode;
  vdec?: VideoDecoder;
  key: boolean;
  lastN: number; // last audio frame submitted to the decoder
  pendingAudio: Map<number, { data: Uint8Array; previous: Uint8Array }>;
  reorderTimer?: number;
  next: number; // jitter buffer: playout time of the next frame
  tail?: { ts: number; fadeAt: number; gain: AudioParam };
  jitter: number; // RFC 3550 interarrival jitter, ms
  transit: number;
  rxBytes: number;
};

export class CallMedia {
  local = new MediaStream();
  mic = true;
  cam = false;
  screen = false; // the video track is a screen or window instead of the camera
  onScreenEnd?: () => void; // sharing stopped from the system's own control
  facing: "user" | "environment" = "user";
  camErr = ""; // why the camera asked for at start did not turn on
  private ctx = new AudioContext({ sampleRate: 48000 });
  private v = loadVoice();
  private input = new Mic(this.ctx);
  private out = speakers(this.ctx, this.v);
  private rx = new Map<string, Rx>();
  private stopped = false;
  private bitrate = 600_000;
  private scale = 1; // camera picture size factor, follows the bitrate down on a bad link
  private skip = 1; // encode every Nth camera frame (24 fps / skip)
  private venc?: VideoEncoder;
  private vcfg?: VideoEncoderConfig;
  private forceKey = false;
  private aenc?: AudioEncoder;
  private kbps = this.v.kbps; // current Opus bitrate: the setting, lowered on loss
  private red = false; // heavy loss: each packet also carries the previous frame
  private weakSig = createSignal(false);
  /** Bad link: our video is paused, voice only (`poll` turns it back on). */
  weak = this.weakSig[0];
  private bad = 0; // polls in a row with a bad / good link
  private good = 0;
  private calm = 5; // good polls needed to resume video; doubles each time it had to stop again
  private ptt = false;
  private unlistenPtt?: UnlistenFn;
  private openUntil = 0;
  private timer = 0;
  private keys = (e: KeyboardEvent) => {
    if (e.code === this.v.pttKey) this.ptt = e.type === "keydown";
  };

  constructor(private onPeers: (p: Peer[]) => void) {}

  async start(video: boolean, space: string) {
    current = this;
    const ch = new Channel<ArrayBuffer>();
    ch.onmessage = (b) => this.receive(b);
    await invoke("call_listen", { ch, space });
    await this.input.open(this.v);
    const dest = this.ctx.createMediaStreamDestination();
    dest.channelCount = 1;
    this.input.gain.connect(dest);
    const t = dest.stream.getAudioTracks()[0];
    this.local.addTrack(t);
    this.pumpAudio(t);
    // Push-to-talk: the window's keys, and on desktop the same key as a global shortcut (Rust
    // `ptt_key`), so it works while another window has the focus.
    addEventListener("keydown", this.keys);
    addEventListener("keyup", this.keys);
    if (this.v.mode === "ptt") {
      this.unlistenPtt = await listen<boolean>("ptt", (e) => (this.ptt = e.payload)).catch(() => undefined);
      await invoke("ptt_key", { key: this.v.pttKey }).catch(() => {});
    }
    if (video) await this.setCam(true).catch((e) => (this.camErr = camError(e)));
    this.timer = window.setInterval(() => this.poll(), 2000);
  }

  stop() {
    this.stopped = true;
    if (current === this) current = undefined;
    clearInterval(this.timer);
    removeEventListener("keydown", this.keys);
    removeEventListener("keyup", this.keys);
    if (this.unlistenPtt) {
      this.unlistenPtt();
      this.unlistenPtt = undefined;
      invoke("ptt_key", { key: null }).catch(() => {});
    }
    this.input.close();
    this.local.getTracks().forEach((t) => t.stop());
    for (const p of this.rx.values()) {
      clearTimeout(p.reorderTimer);
      p.adec.state !== "closed" && p.adec.close();
      p.vdec?.state !== "closed" && p.vdec?.close();
    }
    this.ctx.close();
  }

  /** New settings mid-call: the mic / camera are reopened only if their options changed. */
  async apply(v: Voice) {
    const old = this.v;
    this.v = v;
    this.input.gain.gain.value = v.inVol / 100;
    this.out.gain.value = v.outVol / 100;
    if (v.out !== old.out) (this.ctx as any).setSinkId?.(v.out).catch(() => {});
    if (v.kbps !== old.kbps) this.setKbps(v.kbps);
    if (v.mic !== old.mic || v.ns !== old.ns || v.aec !== old.aec || v.agc !== old.agc) await this.input.open(v).catch(() => {});
    const cam = this.local.getVideoTracks()[0];
    if (v.cam !== old.cam && cam) {
      cam.stop(); // ends its pumpVideo loop
      this.local.removeTrack(cam);
      if (this.cam) await this.setCam(true).catch(() => {});
    }
  }

  setMic(on: boolean) {
    this.mic = on;
    this.local.getAudioTracks().forEach((t) => (t.enabled = on));
  }

  /** Camera on/off; the camera is opened on first use (an audio call can turn it on). */
  async setCam(on: boolean) {
    if (this.screen) return void (this.cam = on); // applied when the sharing stops
    let t = this.local.getVideoTracks()[0];
    if (on && !t) {
      // A chosen device wins; otherwise the front / back camera (phones).
      const pick = this.v.cam ? { deviceId: this.v.cam } : { facingMode: this.facing };
      const s = await navigator.mediaDevices.getUserMedia({ video: { ...pick, width: 640, height: 480, frameRate: 24 } });
      t = s.getVideoTracks()[0];
      this.local.addTrack(t);
      this.pumpVideo(t);
    }
    this.cam = on;
    if (t) t.enabled = on;
    this.forceKey = on;
  }

  /** Screen sharing: the system picker chooses a screen or a window; it replaces the camera track. */
  async setScreen(on: boolean) {
    let t: MediaStreamTrack | undefined;
    if (on) {
      const s = await navigator.mediaDevices.getDisplayMedia({ video: { width: { max: 1920 }, height: { max: 1080 }, frameRate: { max: 15 } }, audio: false });
      t = s.getVideoTracks()[0];
      t.onended = () => {
        if (this.screen && this.local.getVideoTracks()[0] === t) this.setScreen(false).then(() => this.onScreenEnd?.());
      };
    }
    const old = this.local.getVideoTracks()[0];
    old?.stop(); // ends its pumpVideo loop
    if (old) this.local.removeTrack(old);
    this.screen = on;
    if (t) {
      this.local.addTrack(t);
      this.bitrate = Math.max(this.bitrate, 1_000_000); // text needs more than a face
      this.pumpVideo(t);
    } else if (this.cam) await this.setCam(true).catch(() => (this.cam = false));
  }

  /** Front ⇄ back camera: the old track is stopped (its pump ends) and the other one opened. */
  async flipCam() {
    const old = this.local.getVideoTracks()[0];
    this.facing = this.facing === "user" ? "environment" : "user";
    this.v = { ...this.v, cam: "" }; // this call only: by facing, not the chosen device
    old?.stop();
    if (old) this.local.removeTrack(old);
    try {
      await this.setCam(true);
    } catch (e) {
      this.facing = this.facing === "user" ? "environment" : "user";
      await this.setCam(true).catch(() => {});
      throw e;
    }
  }

  /** A participant hung up: drop its tile and decoders. */
  drop(id: string) {
    const p = this.rx.get(id);
    if (!p) return;
    clearTimeout(p.reorderTimer);
    p.audioOut.disconnect();
    p.adec.state !== "closed" && p.adec.close();
    p.vdec?.state !== "closed" && p.vdec?.close();
    this.rx.delete(id);
    this.onPeers([...this.rx.values()]);
  }

  /** Voice gate: push-to-talk key held, or the level above the threshold (+ hangover). */
  private talking(): boolean {
    if (this.v.mode === "ptt") return this.ptt;
    const now = performance.now();
    if (this.input.level() >= this.v.threshold) this.openUntil = now + HANGOVER;
    return now < this.openUntil;
  }

  private setKbps(k: number) {
    this.kbps = k;
    if (this.aenc?.state === "configured") this.aenc.configure(opus(k));
  }

  // Audio payload: frame number u32 | length u16 | frame [| previous frame, while `red`].
  private async pumpAudio(track: MediaStreamTrack) {
    let n = 0;
    let prev = new Uint8Array(0);
    const queue: Uint8Array[] = [];
    let sending = false;
    const drain = async () => {
      sending = true;
      while (!this.stopped && this.mic && queue.length) await send(AUDIO, queue.shift()!);
      queue.length = 0;
      sending = false;
    };
    const enc = (this.aenc = new AudioEncoder({
      output: (c) => {
        if (this.stopped || !this.mic) return;
        const seq = n++;
        const cur = bytes(c);
        const extra = this.red ? prev : new Uint8Array(0);
        prev = cur;
        const b = new Uint8Array(6 + cur.length + extra.length);
        const dv = new DataView(b.buffer);
        dv.setUint32(0, seq);
        dv.setUint16(4, cur.length);
        b.set(cur, 6);
        b.set(extra, 6 + cur.length);
        // One IPC send at a time preserves packet order. Under load, keep the latest speech.
        if (queue.length >= MAX_AUDIO_SEND_QUEUE) queue.shift();
        queue.push(b);
        if (!sending) void drain();
      },
      error: () => {},
    }));
    enc.configure(opus(this.kbps));
    const r = frames<AudioData>(track, MAX_AUDIO_QUEUE);
    while (!this.stopped) {
      const { value, done } = await r.read();
      if (done) break;
      if (!this.stopped && this.mic && enc.state === "configured" && enc.encodeQueueSize < MAX_AUDIO_QUEUE && this.talking()) enc.encode(value);
      value.close();
    }
    enc.state !== "closed" && enc.close();
  }

  // Phones: frames come rotated by metadata (portrait) and the hardware VP8 encoder may refuse the
  // stream, so the encoder is sized by the actual frames and falls back to software on an error.
  private async pumpVideo(track: MediaStreamTrack) {
    let soft = false;
    let fails = 0;
    let enc: VideoEncoder | undefined;
    const open = (w: number, h: number) => {
      enc?.state !== "closed" && enc?.close();
      this.vcfg = { codec: "vp8", width: w, height: h, bitrate: this.bitrate, framerate: 24, latencyMode: "realtime", hardwareAcceleration: soft ? "prefer-software" : "no-preference" };
      enc = this.venc = new VideoEncoder({
        output: (c) => send(c.type === "key" ? VIDEO_KEY : VIDEO_DELTA, bytes(c)),
        error: (e) => {
          console.warn("video encoder", e);
          soft = true; // the next frame reopens it in software
          fails++;
        },
      });
      enc.configure(this.vcfg);
      this.forceKey = true;
    };
    const r = frames<VideoFrame>(track);
    let rot: OffscreenCanvasRenderingContext2D | undefined;
    let small: OffscreenCanvasRenderingContext2D | undefined;
    let n = 0;
    let seen = 0;
    while (!this.stopped) {
      const { value, done } = await r.read();
      if (done) break;
      let f = value;
      // Rotated by metadata: draw upright (drawImage applies the rotation), the receiver gets plain pixels.
      if ((value as any).rotation) {
        if (rot?.canvas.width !== value.displayWidth || rot.canvas.height !== value.displayHeight)
          rot = new OffscreenCanvas(value.displayWidth, value.displayHeight).getContext("2d")!;
        rot.drawImage(value, 0, 0, value.displayWidth, value.displayHeight);
        f = new VideoFrame(rot.canvas, { timestamp: value.timestamp });
        value.close();
      }
      // Bad link: a smaller picture stays sharp where a big one turns to blocks (screen text keeps its size).
      const s = this.screen ? 1 : this.scale;
      if (s < 1) {
        const w = Math.round((f.displayWidth * s) / 2) * 2, h = Math.round((f.displayHeight * s) / 2) * 2;
        if (small?.canvas.width !== w || small.canvas.height !== h) small = new OffscreenCanvas(w, h).getContext("2d")!;
        small.drawImage(f, 0, 0, w, h);
        const g = new VideoFrame(small.canvas, { timestamp: f.timestamp });
        f.close();
        f = g;
      }
      if (fails > 2) {
        f.close();
        continue; // no working encoder here: the call goes on without our video
      }
      if (!enc || enc.state === "closed" || this.vcfg?.width !== f.displayWidth || this.vcfg?.height !== f.displayHeight || (soft && this.vcfg.hardwareAcceleration !== "prefer-software"))
        open(f.displayWidth, f.displayHeight);
      // Busy encoder (slow PC): skip a frame rather than build up delay.
      if ((this.cam || this.screen) && !this.weak() && enc!.state === "configured" && enc!.encodeQueueSize < 2 && seen++ % this.skip === 0) {
        enc!.encode(f, { keyFrame: this.forceKey || n++ % KEY_EVERY === 0 });
        this.forceKey = false;
      }
      f.close();
    }
    enc?.state !== "closed" && enc?.close();
  }

  /** Every 2 s: link stats per participant, then bitrate adaptation by the worst loss. */
  private async poll() {
    const links = await invoke<{ id: string; account: string; rtt: number; loss: number; relay: boolean }[]>("call_stats").catch(() => undefined);
    if (this.stopped || !links) return;
    let loss = 0, rtt = 0;
    // A connection gone (someone from outside the call's chat leaves without a signal we see): drop the tile.
    for (const id of [...this.rx.keys()]) if (!links.some((l) => l.id === id)) this.drop(id);
    for (const l of links) {
      const p = this.peer(l.id); // a silent participant still gets a tile
      p.setAccount(l.account);
      p.setNet({ rtt: l.rtt, loss: l.loss, relay: l.relay, kbps: Math.round((p.rxBytes * 8) / 2000) });
      p.rxBytes = 0;
      loss = Math.max(loss, l.loss);
      rtt = Math.max(rtt, l.rtt);
    }
    // Voice only on a bad link (~4 s of it); video back once it stays clean, waiting longer each time.
    this.bad = loss > 0.15 || rtt > 1000 ? this.bad + 1 : 0;
    this.good = loss < 0.03 && rtt < 500 ? this.good + 1 : 0;
    if (!this.weak() && this.bad >= 2) this.weakSig[1](true);
    else if (this.weak() && this.good >= this.calm) {
      this.weakSig[1](false);
      this.calm = Math.min(this.calm * 2, 30);
      this.forceKey = true;
    }
    // Audio: redundancy on heavy loss; bitrate down on loss, back up to the setting when clean.
    this.red = loss > 0.03 || (this.red && loss > 0.005);
    const k = loss > 0.1 ? Math.max(16, this.kbps * 0.75) : loss < 0.02 ? Math.min(this.v.kbps, this.kbps * 1.2) : this.kbps;
    if (Math.abs(k - this.kbps) >= 2) this.setKbps(Math.round(k));
    // Video: bitrate down on loss or a long delay (queues building up), up when clean; picture size
    // and frame rate follow the bitrate (the encoder reopens at the new size with a key frame).
    if (!this.venc || !this.vcfg || this.venc.state !== "configured") return;
    const max = this.screen ? 2_000_000 : 1_200_000;
    const b = loss > 0.05 || rtt > 400 ? Math.max(150_000, this.bitrate * 0.7) : loss < 0.01 && rtt < 250 ? Math.min(max, this.bitrate * 1.1) : this.bitrate;
    this.scale = b < 250_000 ? 0.5 : b < 450_000 ? 0.75 : 1;
    this.skip = b < 250_000 ? 2 : 1;
    if (Math.abs(b - this.bitrate) < 20_000) return;
    this.bitrate = Math.round(b);
    this.venc.configure((this.vcfg = { ...this.vcfg, bitrate: this.bitrate }));
    this.forceKey = true;
  }

  private peer(id: string): Rx {
    let p = this.rx.get(id);
    if (p) return p;
    const canvas = document.createElement("canvas");
    const adec = new AudioDecoder({ output: (d) => this.play(p!, d), error: () => {} });
    adec.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 1 });
    const [net, setNet] = createSignal<Net>();
    const [account, setAccount] = createSignal<string>();
    const audioOut = this.ctx.createGain();
    audioOut.connect(this.out);
    p = { id, account, setAccount, canvas, videoAt: 0, talkAt: 0, net, setNet, adec, audioOut, key: false, lastN: -1, pendingAudio: new Map(), next: 0, jitter: 0, transit: NaN, rxBytes: 0 };
    this.rx.set(id, p);
    this.onPeers([...this.rx.values()]);
    return p;
  }

  private receive(buf: ArrayBuffer) {
    if (this.stopped) return;
    const v = new DataView(buf);
    const kind = v.getUint8(0);
    const id = [...new Uint8Array(buf, 1, 4)].map((b) => b.toString(16).padStart(2, "0")).join("");
    const data = new Uint8Array(buf, 13);
    if (kind === KEY_REQUEST) return void (this.forceKey = true); // a peer lost a frame, or our queue dropped one
    const p = this.peer(id);
    p.rxBytes += buf.byteLength;
    if (kind === AUDIO) return this.receiveAudio(p, data);
    const timestamp = Math.round(performance.now() * 1000);
    if (kind === VIDEO_KEY) p.key = true;
    if (!p.key) return;
    if (!p.vdec || p.vdec.state === "closed") {
      const ctx = p.canvas.getContext("2d")!;
      p.vdec = new VideoDecoder({
        output: (f) => {
          if (p.canvas.width !== f.displayWidth) p.canvas.width = f.displayWidth;
          if (p.canvas.height !== f.displayHeight) p.canvas.height = f.displayHeight;
          ctx.drawImage(f, 0, 0);
          f.close();
          p.videoAt = Date.now();
        },
        // Broken stream: start over from the next key frame.
        error: () => ((p.key = false), send(KEY_REQUEST, new Uint8Array())),
      });
      p.vdec.configure({ codec: "vp8" });
    }
    p.vdec.decode(new EncodedVideoChunk({ type: kind === VIDEO_KEY ? "key" : "delta", timestamp, data }));
  }

  private receiveAudio(p: Rx, data: Uint8Array) {
    if (data.length < 6) return;
    const dv = new DataView(data.buffer, data.byteOffset, data.byteLength);
    const n = dv.getUint32(0);
    const len = dv.getUint16(4);
    if (!len || len > data.length - 6 || n <= p.lastN || p.pendingAudio.has(n)) return;
    p.talkAt = Date.now(); // the sender's voice gate sends audio only while they speak
    // Jitter from frame numbers (the sender's clock) vs arrival time.
    const transit = performance.now() - (n * FRAME_US) / 1000;
    const dd = Math.abs(transit - p.transit);
    // Consecutive frames only; a jump of ≥0.5 s is a voice-gate pause, not jitter.
    if (dd < 500) p.jitter += (dd - p.jitter) / 16;
    p.transit = transit;
    if (p.lastN < 0) p.lastN = n - 1;
    p.pendingAudio.set(n, { data: data.subarray(6, 6 + len), previous: data.subarray(6 + len) });
    this.decodeAudio(p, p.pendingAudio.size >= MAX_AUDIO_QUEUE);
  }

  private decodeAudio(p: Rx, skipGap: boolean) {
    const before = p.lastN;
    const decode = (n: number, data: Uint8Array) => {
      p.lastN = n;
      if (p.adec.state === "configured" && p.adec.decodeQueueSize < MAX_AUDIO_QUEUE) {
        p.adec.decode(new EncodedAudioChunk({ type: "key", timestamp: n * FRAME_US, data }));
      }
    };
    while (p.pendingAudio.size) {
      const next = p.lastN + 1;
      const packet = p.pendingAudio.get(next);
      const previous = p.pendingAudio.get(next + 1)?.previous;
      if (packet) {
        p.pendingAudio.delete(next);
        decode(next, packet.data);
      } else if (previous?.length) {
        decode(next, previous);
      } else if (skipGap) {
        p.lastN = Math.min(...p.pendingAudio.keys()) - 1;
        skipGap = false;
      } else {
        if (p.reorderTimer === undefined || p.lastN !== before) {
          clearTimeout(p.reorderTimer);
          p.reorderTimer = window.setTimeout(() => {
            p.reorderTimer = undefined;
            this.decodeAudio(p, true);
          }, AUDIO_REORDER_MS);
        }
        return;
      }
    }
    clearTimeout(p.reorderTimer);
    p.reorderTimer = undefined;
  }

  /** Jitter buffer: recover redundant frames when available and keep playback ordered. */
  private play(p: Rx, d: AudioData) {
    const now = this.ctx.currentTime;
    const target = Math.min(0.25, AUDIO_BUFFER + (3 * p.jitter) / 1000);
    if (this.stopped || p.next > now + 3 * target) {
      d.close();
      return;
    }
    const buf = this.ctx.createBuffer(1, d.numberOfFrames, d.sampleRate);
    d.copyTo(buf.getChannelData(0), { planeIndex: 0, format: "f32-planar" });
    const ts = d.timestamp;
    d.close();
    const fade = Math.min(AUDIO_FADE, buf.duration / 3);
    const start = p.next <= now ? now + target : p.next;
    const frameGain = this.ctx.createGain();
    const tail = p.tail;
    // Keep a scheduled fade once the audio thread may have started applying it.
    if (tail && ts === tail.ts + FRAME_US && tail.fadeAt > now + AUDIO_FADE) {
      tail.gain.cancelScheduledValues(tail.fadeAt);
      frameGain.gain.setValueAtTime(1, start);
    } else {
      frameGain.gain.value = 0;
      frameGain.gain.setValueAtTime(0, start);
      frameGain.gain.linearRampToValueAtTime(1, start + fade);
    }
    frameGain.connect(p.audioOut);
    const src = this.ctx.createBufferSource();
    src.buffer = buf;
    src.connect(frameGain);
    src.start(start);
    p.next = start + buf.duration;
    const fadeAt = p.next - fade;
    frameGain.gain.setValueAtTime(1, fadeAt);
    frameGain.gain.linearRampToValueAtTime(0, p.next);
    p.tail = { ts, fadeAt, gain: frameGain.gain };
  }
}

/** Ring tones by Web Audio: "in" (incoming, two short beeps) or "out" (ringback). Returns stop(). */
export function ring(kind: "in" | "out"): () => void {
  const ctx = new AudioContext();
  const beep = (at: number, len: number, f: number) => {
    const o = ctx.createOscillator(), g = ctx.createGain();
    o.frequency.value = f;
    g.gain.setValueAtTime(0.15, at);
    g.gain.setValueAtTime(0, at + len);
    o.connect(g).connect(ctx.destination);
    o.start(at);
    o.stop(at + len);
  };
  const once = () => {
    const t = ctx.currentTime;
    if (kind === "in") {
      beep(t, 0.25, 880);
      beep(t + 0.35, 0.25, 880);
    } else beep(t, 1, 425);
  };
  once();
  const timer = setInterval(once, kind === "in" ? 2000 : 4000);
  return () => {
    clearInterval(timer);
    ctx.close();
  };
}
