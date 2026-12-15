// Media bubbles (§8.2): photo, video, voice, video note, file; downloads with progress (§8.3).
import { createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ask, save } from "@tauri-apps/plugin-dialog";
import { decode } from "blurhash";
import { Captions, CircleDashed, Download, ExternalLink, FileText, Headphones, LoaderCircle, Pause, Play, RotateCw, Save } from "lucide-solid";
import { toast } from "./toast";
import { didPlay, waveBlob } from "./voice-audio";

export type Media = {
  kind: "file" | "photo" | "video" | "voice" | "videonote";
  name: string | null;
  mime: string;
  size: number;
  blurhash: string | null;
  wave: number[] | null;
  duration_ms: number | null;
  dims: [number, number] | null;
  /** Shared by the media of one album. */
  album: string | null;
  path: string | null;
};

const [progress, setProgress] = createSignal<Record<string, number>>({});
let mediaScope = "";
let mediaEpoch = 0;
// One download per message and session: the bubble and viewer may both ask.
const running = new Map<string, Promise<string>>();
const cached = new Map<string, string>();
export const setMediaScope = (space: string) => {
  if (mediaScope === space) return;
  mediaScope = space;
  mediaEpoch++;
  running.clear();
  cached.clear();
  setProgress({});
  setSttLive(null);
  setSttPct(null);
};
listen<{ space: string; id: string; done: number }>("progress", ({ payload }) => {
  if (mediaScope === payload.space && running.has(payload.id))
    setProgress((p) => ({ ...p, [payload.id]: payload.done }));
});
const download = (space: string, id: string) => {
  if (!space || space !== mediaScope) return Promise.reject("session retired");
  const pending = running.get(id);
  if (pending) return pending;
  const epoch = mediaEpoch;
  const task = invoke<string>("fetch_media", { id, space }).then((p) => {
    if (epoch !== mediaEpoch) throw "session retired";
    cached.delete(id);
    cached.set(id, p);
    if (cached.size > 128) cached.delete(cached.keys().next().value!);
    return p;
  }).finally(() => {
    if (epoch !== mediaEpoch) return;
    running.delete(id);
    setProgress((values) => {
      if (!(id in values)) return values;
      const next = { ...values };
      delete next[id];
      return next;
    });
  });
  running.set(id, task);
  return task;
};

const android = /Android/.test(navigator.userAgent);

/** "Save": on Android into Pictures/Movies/Downloads (MediaStore); on desktop through the save dialog. */
export async function saveAs(id: string, m: Media) {
  if (android) {
    const where = await invoke<string>("save_download", { id });
    toast(`Сохранено в «${where}»`);
    return;
  }
  // Photos from a phone gallery may come without a name; Android needs one with an extension.
  const to = await save({ defaultPath: m.name ?? `mycel.${m.mime.split(/[/;]/)[1] ?? "bin"}` });
  if (to) await invoke("save_media", { id, to });
}

export const size = (n: number) =>
  n < 1024 ? `${n} Б` : n < 1 << 20 ? `${(n / 1024).toFixed(0)} КБ` : n < 1 << 30 ? `${(n / (1 << 20)).toFixed(1)} МБ` : `${(n / (1 << 30)).toFixed(2)} ГБ`;
const clock = (ms: number) => `${Math.floor(ms / 60000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")}`;
export const label = (m: Media) =>
  ({ file: `📎 ${m.name ?? "Файл"}`, photo: m.mime.endsWith(";sticker") ? "Стикер" : m.mime.startsWith("image/gif") ? "🖼 GIF" : "🖼 Фото", video: "🎬 Видео", voice: "🎤 Голосовое" + (m.duration_ms ? " · " + clock(m.duration_ms) : ""), videonote: "📹 Видеосообщение" })[m.kind];

function blurUrl(hash: string, w: number, h: number) {
  const fit = Math.max(w, h);
  const cw = Math.max(1, Math.round(32 * w / fit)), ch = Math.max(1, Math.round(32 * h / fit));
  const c = document.createElement("canvas");
  c.width = cw;
  c.height = ch;
  const ctx = c.getContext("2d");
  if (!ctx || hash.length > 166) return "";
  try {
    const img = ctx.createImageData(cw, ch);
    img.data.set(decode(hash, cw, ch));
    ctx.putImageData(img, 0, 0);
    return c.toDataURL();
  } catch { return ""; }
}

/** A thin spinning ring; the arc grows with the download. */
const Ring = (p: { pct: number }) => (
  <svg class="ring" viewBox="0 0 36 36"><circle cx="18" cy="18" r="15" pathLength="100" stroke-dasharray={`${Math.max(8, p.pct)} 100`} /></svg>
);

/** The file of a media message: downloads it (at once when `auto`) and shows the progress. */
export function useMedia(id: string, m: Media, auto: boolean, near?: () => HTMLElement) {
  const space = mediaScope, epoch = mediaEpoch;
  const [path, setPath] = createSignal(m.path ?? cached.get(id) ?? null);
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal("");
  const src = () => (path() ? convertFileSrc(path()!) : "");
  let disposed = false;
  onCleanup(() => { disposed = true; });
  const fetch = async () => {
    if (busy()) return;
    setBusy(true);
    setErr("");
    try {
      const result = await download(space, id);
      if (!disposed && epoch === mediaEpoch) setPath(result);
    } catch (e) {
      if (!disposed && epoch === mediaEpoch) {
        setErr("Не удалось скачать: никого с файлом нет на связи");
        console.warn(e);
      }
    }
    if (!disposed) setBusy(false);
  };
  onMount(() => {
    if (path() || !auto) return;
    const node = near?.();
    if (!node || !("IntersectionObserver" in window)) { void fetch(); return; }
    const observer = new IntersectionObserver((entries) => {
      if (!disposed && entries.some((e) => e.isIntersecting)) {
        observer.disconnect();
        void fetch();
      }
    }, { rootMargin: "160px" });
    observer.observe(node);
    onCleanup(() => observer.disconnect());
  });
  const pct = () => Math.min(100, Math.round(((progress()[id] ?? 0) / Math.max(1, m.size)) * 100));
  // Telegram-style: a spinning ring while downloading, else a download button.
  const dlIcon = () => (
    <Show when={busy()} fallback={<button class="icon" onClick={(e) => (e.stopPropagation(), fetch())} title="Скачать"><Download size={18} /></button>}>
      <Ring pct={pct()} />
    </Show>
  );
  const status = () => <span class="muted small">{busy() ? `${pct()}% из ${size(m.size)}` : size(m.size)}</span>;
  const waiting = () => <div class="dl">{dlIcon()}{status()}</div>;
  return { path, src, err, waiting, dlIcon, status, busy, pct, fetch };
}

/** `tile`: a cell of an album grid, which sets the size. `onView` opens the full-screen viewer. */
export function MediaView(p: {
  id: string; m: Media; onView: () => void; tile?: boolean;
  canReport?: boolean; played?: boolean; group?: boolean;
}) {
  // Keep voice playback unchanged. Visual media well outside the scrollport
  // shouldn't download/decode a whole chat's photos and videos at once.
  let tile!: HTMLDivElement;
  const near = ["photo", "video", "videonote"].includes(p.m.kind) ? () => tile : undefined;
  const { path, src, err, waiting, dlIcon, status, busy, pct, fetch } = useMedia(p.id, p.m, ["photo", "voice", "videonote"].includes(p.m.kind) || p.m.size <= 20 << 20, near);
  const dims = p.m.dims?.every((n) => Number.isInteger(n) && n > 0 && n <= 65_535) ? p.m.dims : null;
  const [w, h] = dims ?? [4, 3];
  const blur = p.m.blurhash ? blurUrl(p.m.blurhash, w, h) : "";
  // Not here yet: the blurred preview (or a grey box) of the right shape, the ring in the middle.
  const placeholder = () => (
    <div class="photo" style={p.tile ? {} : { "aspect-ratio": `${w} / ${h}` }}>
      <Show when={blur}><img class="blur" src={blur} alt="" /></Show>
      <div class="over">{waiting()}</div>
    </div>
  );
  return (
    <div class="media" ref={tile}>
      <Switch>
        <Match when={p.m.kind === "photo"}>
          <Show when={path()} fallback={placeholder()}>
            <button type="button" class="photo photo-open" aria-label="Открыть фото целиком" onClick={p.onView}
              style={p.tile ? {} : { "aspect-ratio": `${w} / ${h}` }}>
              <img src={src()} alt="" loading="lazy" decoding="async" />
            </button>
          </Show>
        </Match>
        <Match when={p.m.kind === "video"}>
          <Show when={path()} fallback={placeholder()}>
            {/* #t: Android's WebView shows no first frame without it. */}
            <button class="video" onClick={p.onView} title="Смотреть видео">
              <video src={`${src()}#t=0.1`} preload="metadata" muted playsinline />
              <span class="playbtn"><Play size={22} /></span>
            </button>
          </Show>
        </Match>
        <Match when={p.m.kind === "voice"}>
          <Voice id={p.id} m={p.m} src={src()} path={path()} busy={busy()} pct={pct()} fetch={fetch}
            canReport={p.canReport} played={p.played} group={p.group} />
          <Show when={path()}><Transcript id={p.id} path={path()!} /></Show>
        </Match>
        <Match when={p.m.kind === "videonote"}>
          <Show when={path()} fallback={<div class="circle empty">{waiting()}</div>}>
            <Circle src={src()} />
            <Transcript id={p.id} path={path()!} />
          </Show>
        </Match>
        <Match when={p.m.kind === "file"}>
          <div class="file">
            <Show when={path()} fallback={dlIcon()}><FileText size={28} /></Show>
            <div class="grow">
              <div class="ellipsis" title={p.m.name ?? ""}>{p.m.name ?? "Файл"}</div>
              <Show when={path()} fallback={status()}>
                <div class="actions">
                  <span class="muted small">{size(p.m.size)}</span>
                  <button class="link" onClick={() => invoke("open_media", { id: p.id })}><ExternalLink size={14} /> Открыть</button>
                  <button class="link" onClick={() => saveAs(p.id, p.m)}><Save size={14} /> {android ? "Сохранить" : "Сохранить как"}</button>
                </div>
              </Show>
            </div>
          </div>
        </Match>
      </Switch>
      <Show when={err()}><p class="error small">{err()}</p></Show>
    </div>
  );
}

let activeVoice: HTMLAudioElement | undefined;

function selectVoice(audio: HTMLAudioElement) {
  if (activeVoice === audio) return;
  const previous = activeVoice;
  activeVoice = audio;
  previous?.pause();
}

function playVoice(audio: HTMLAudioElement) {
  selectVoice(audio);
  void audio.play().catch(() => { if (activeVoice === audio) activeVoice = undefined; });
}

function Voice(p: {
  id: string; m: Media; src: string; path: string | null; busy: boolean; pct: number; fetch: () => void;
  canReport?: boolean; played?: boolean; group?: boolean;
}) {
  let audio!: HTMLAudioElement;
  let disposed = false, reported = false, frame = 0;
  let fallback: string | undefined, preparing: Promise<void> | undefined;
  let manualEnd = false;
  let drag: number | undefined, resume = false, seekNo = 0;
  const [playing, setPlaying] = createSignal(false);
  const [preparingSeek, setPreparingSeek] = createSignal(false);
  const [pos, setPos] = createSignal(0);
  const [preview, setPreview] = createSignal<number>();
  const [rate, setRate] = createSignal(1);
  const [duration, setDuration] = createSignal(0);
  const len = () => duration() || p.m.duration_ms || 0;
  // Imported notes may lack both app duration and WebM cues. Keep the control
  // interactive as a fraction until the first seek supplies the actual length.
  const canIndex = () => p.m.size <= (16 << 20) && len() <= 30 * 60_000;
  const seekable = () => !!p.path && (!!len() || canIndex());
  const sliderMax = () => len() || 1000;
  const current = () => len() ? Math.min(preview() ?? pos(), len()) : pos();
  const sliderPos = () => len() ? current() : preview() ?? 0;
  const ratio = () => Math.min(1, sliderPos() / sliderMax());
  const bars = p.m.wave?.length ? p.m.wave.slice(0, 64) : Array(48).fill(55);
  const report = () => {
    if (disposed || reported || !p.canReport || !didPlay(audio, len())) return;
    reported = true;
    void invoke("mark_voice_played", { id: p.id }).catch(() => { reported = false; });
  };
  const tick = () => {
    if (disposed || audio.paused) return;
    if (drag === undefined && !preparingSeek()) setPos(audio.currentTime * 1000);
    frame = requestAnimationFrame(tick);
  };
  const toggle = () => {
    if (!p.path) return p.fetch();
    if (preparingSeek()) return;
    if (audio.paused) playVoice(audio);
    else audio.pause();
  };
  onCleanup(() => {
    disposed = true;
    cancelAnimationFrame(frame);
    audio.pause();
    if (activeVoice === audio) activeVoice = undefined;
    if (fallback) URL.revokeObjectURL(fallback);
  });

  // Some WebViews accept a currentTime assignment but jump back to 0 on a stream
  // without a seek index. Decode lazily on the device, not for the entire chat.
  const prepare = async () => {
    if (!p.path || fallback || !canIndex()) return;
    const samples = await decodeVoice(p.path, 24000);
    if (disposed) return;
    fallback = URL.createObjectURL(waveBlob(samples, 24000));
    setDuration(samples.length / 24);
    audio.src = fallback;
    audio.load();
  };
  const seek = async (ms: number, relative = false) => {
    if (!seekable()) return;
    const seq = ++seekNo;
    const target = Math.max(0, Math.min(ms, sliderMax()));
    const fraction = relative ? target / sliderMax() : undefined;
    resume ||= !audio.paused;
    audio.pause();
    setPreview(target);
    setPreparingSeek(true);
    try {
      const ranges = audio.seekable;
      const indexed = Number.isFinite(audio.duration) && ranges.length > 0 &&
        ranges.end(ranges.length - 1) * 1000 + 100 >= target;
      if (!fallback && canIndex() && (!indexed || !len() || p.m.mime.includes("webm"))) {
        try {
          await (preparing ??= prepare().finally(() => { preparing = undefined; }));
        } catch (error) {
          if (!indexed) throw error; // native seek can still work if the decoder is unavailable
        }
      }
      if (disposed || seq !== seekNo) return;
      if (!len()) throw new Error("Voice duration unavailable");
      const dest = Math.min(len(), Math.max(0, fraction === undefined ? ms : fraction * len()));
      manualEnd = dest >= len();
      audio.currentTime = dest / 1000;
      setPos(dest);
      if (resume && activeVoice === audio && dest < len()) playVoice(audio);
    } catch {
      if (!disposed && seq === seekNo) {
        if (resume && activeVoice === audio) playVoice(audio);
        toast("Не удалось перемотать запись. Попробуйте ещё раз");
      }
    } finally {
      if (seq === seekNo) {
        resume = false;
        setPreview(undefined);
        setPreparingSeek(false);
      }
    }
  };
  const at = (e: PointerEvent) => {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return Math.round(Math.min(1, Math.max(0, (e.clientX - r.left) / Math.max(1, r.width))) * sliderMax());
  };
  const begin = (e: PointerEvent & { currentTarget: HTMLInputElement }) => {
    if (!e.isPrimary || e.button !== 0 || !seekable() || preparingSeek()) return;
    e.preventDefault();
    e.stopPropagation();
    e.currentTarget.focus({ preventScroll: true });
    e.currentTarget.setPointerCapture(e.pointerId);
    drag = e.pointerId;
    resume = !audio.paused;
    audio.pause();
    setPreview(at(e));
  };
  const end = (e: PointerEvent) => {
    if (drag !== e.pointerId) return;
    drag = undefined;
    if (e.type === "pointerup") void seek(at(e), true);
    else {
      setPreview(undefined);
      if (resume && activeVoice === audio) playVoice(audio);
      resume = false;
    }
  };
  const key = (e: KeyboardEvent) => {
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      toggle();
      return;
    }
    const jump: Record<string, number> = {
      ArrowLeft: current() - 5000, ArrowRight: current() + 5000,
      ArrowDown: current() - 1000, ArrowUp: current() + 1000, Home: 0, End: Infinity,
    };
    if (!(e.key in jump)) return;
    e.preventDefault();
    void seek(jump[e.key]);
  };
  const action = () => !p.path ? "Скачать голосовое" : playing() ? "Пауза" : "Воспроизвести голосовое";
  const confirmation = () => p.played ? p.group ? "Слушал хотя бы один участник" : "Собеседник включил голосовое"
    : "Подтверждения нет. У собеседника могут быть выключены отметки";
  return (
    <div class="voice" classList={{ listening: playing() }}>
      <button class="icon play" onClick={toggle} title={action()} aria-label={action()} disabled={p.busy || preparingSeek()}>
        {p.busy ? <Ring pct={p.pct} /> : preparingSeek() ? <LoaderCircle class="spin" size={18} /> : !p.path ? <Download size={19} /> :
          playing() ? <Pause size={18} fill="currentColor" /> : <Play size={18} fill="currentColor" />}
      </button>
      <div class="voice-track">
        <div class="wave" classList={{ dragging: preview() !== undefined }}>
          <For each={bars}>
            {(v, i) => <i style={{ height: `${10 + (v / 255) * 83}%` }} classList={{ done: (i() + 0.5) / bars.length <= ratio() }} />}
          </For>
          <span class="wave-pin" style={{ left: `${ratio() * 100}%` }} />
          <input type="range" min="0" max={sliderMax()} step="1" value={Math.round(sliderPos())} disabled={!seekable()}
            aria-label="Перемотать голосовое" aria-valuetext={len() ? `${clock(current())} из ${clock(len())}` : "Длительность пока неизвестна"}
            onPointerDown={begin} onPointerMove={(e) => drag === e.pointerId && setPreview(at(e))}
            onPointerUp={end} onPointerCancel={end} onLostPointerCapture={end} onKeyDown={key}
            onInput={(e) => drag === undefined && void seek(e.currentTarget.valueAsNumber, true)} />
        </div>
        <div class="voice-info">
          <span class="voice-time">{clock(current())} / {len() ? clock(len()) : "–:––"}</span>
          <Show when={p.played !== undefined}>
            <span class="voice-receipt" classList={{ confirmed: p.played }} title={confirmation()} aria-label={confirmation()}>
              {p.played ? <Headphones size={13} /> : <CircleDashed size={13} />}<span>{p.played ? "Прослушано" : "Нет отметки"}</span>
            </span>
          </Show>
        </div>
      </div>
      <button class="rate" title="Скорость воспроизведения" aria-label={`Скорость ${rate()}×`}
        onClick={() => { const r = rate() === 1 ? 1.5 : rate() === 1.5 ? 2 : 1; setRate(r); audio.playbackRate = r; }}>{rate()}×</button>
      <audio ref={audio} src={p.src || undefined} preload="metadata"
        onPlay={() => {
          if (audio.paused) return;
          manualEnd = false;
          selectVoice(audio);
          audio.playbackRate = rate();
          setPlaying(true);
          cancelAnimationFrame(frame);
          tick();
        }}
        onPause={() => {
          if (!audio.paused) return;
          cancelAnimationFrame(frame);
          setPlaying(false);
          report();
        }}
        onEnded={() => {
          report();
          setPlaying(false);
          if (activeVoice !== audio || disposed || manualEnd) return;
          setPos(0);
          activeVoice = undefined;
          const all = Array.from(audio.closest(".msgs")?.querySelectorAll<HTMLAudioElement>(".voice audio") ?? []);
          const next = all[all.indexOf(audio) + 1];
          if (next?.getAttribute("src")) playVoice(next);
        }}
        onDurationChange={() => Number.isFinite(audio.duration) && audio.duration > 0 && setDuration(audio.duration * 1000)}
        onTimeUpdate={report} />
    </div>
  );
}

// Voice → text on this device (whisper.cpp, stt.rs): the model is downloaded once, the text stays local.
const [sttPct, setSttPct] = createSignal<number | null>(null);
const pref = (k: string, d: string) => { try { return localStorage.getItem(k) ?? d; } catch { return d; } };
const keep = (k: string) => (v: string) => { try { localStorage.setItem(k, v); } catch {} };
/** Settings: "button" | "auto" (once the model is here) | "off"; the text "full" | "short" (two lines, tap opens). */
export const [sttMode, setSttModeRaw] = createSignal(pref("stt_mode", "button"));
export const [sttView, setSttViewRaw] = createSignal(pref("stt_view", "full"));
/** Model: "fast" (base, worse on Russian) | "accurate" (small). */
export const [sttKind, setSttKindRaw] = createSignal(pref("stt_kind", "auto"));
export const setSttKind = (v: string) => (setSttKindRaw(v), keep("stt_kind")(v));
export const sttMb = (k = sttKind()) => (k === "fast" ? 60 : k === "accurate" ? 190 : 133);
export const setSttMode = (v: string) => (setSttModeRaw(v), keep("stt_mode")(v));
export const setSttView = (v: string) => (setSttViewRaw(v), keep("stt_view")(v));
let sttQueue: Promise<unknown> = Promise.resolve(); // one whisper at a time: auto mode may start many
listen<{ done: number; total: number }>("stt-progress", (e) => setSttPct(Math.round((e.payload.done / Math.max(1, e.payload.total || sttMb() << 20)) * 100)));
/** The voice being recognised: text so far and percent (one at a time, see sttQueue). */
type Segment = { id: string; text: string; pct: number };
const [sttLive, setSttLive] = createSignal<Segment | null>(null);
listen<[string, Segment]>("stt-segment", ({ payload: [space, segment] }) => {
  if (space === mediaScope) setSttLive(segment);
});

/** Decode locally. Transcription needs 16 kHz; playback keeps the higher voice bandwidth. */
async function decodeVoice(path: string, hz: number, space = mediaScope) {
  const data = await invoke<ArrayBuffer>("read_media", { space, path });
  const a = await new OfflineAudioContext(1, 1, hz).decodeAudioData(data).catch(() => {
    throw "Не удалось разобрать звук: формат не поддерживается этим устройством";
  });
  return a.getChannelData(0);
}

function Transcript(p: { id: string; path: string }) {
  const space = mediaScope, epoch = mediaEpoch;
  let disposed = false;
  const active = () => !disposed && epoch === mediaEpoch;
  onCleanup(() => { disposed = true; });
  const [text, setText] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal("");
  const [open, setOpen] = createSignal(false);
  const recognize = async () => {
    if (!active()) return;
    setBusy(true);
    const pcm = await decodeVoice(p.path, 16000, space);
    if (!active()) return;
    try {
      const text = await invoke<string>("transcribe", new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength), { headers: { space, id: p.id, model: sttKind() } });
      if (active()) setText(text);
    } finally {
      if (active()) setSttLive(null);
    }
  };
  const live = () => (busy() && sttLive()?.id === p.id ? sttLive() : null);
  const queued = () => {
    const job = sttQueue.then(recognize);
    sttQueue = job.catch(() => {});
    return job;
  };
  onMount(async () => {
    const t = await invoke<string | null>("transcript", { space, id: p.id }).catch(() => null);
    if (!active()) return;
    setText(t);
    if (t === null && sttMode() === "auto" && (await invoke<boolean>("stt_model", { model: sttKind() }).catch(() => false)))
      queued().catch((e) => setErr(String(e))).finally(() => setBusy(false));
  });
  const run = async () => {
    if (busy()) return;
    setErr("");
    try {
      if (!(await invoke<boolean>("stt_model", { model: sttKind() }))) {
        const q = `Скачать модель распознавания речи (${sttMb()} МБ)? Звук расшифровывается на этом устройстве и никуда не отправляется.`;
        if (!(await ask(q, { title: "Расшифровка", okLabel: "Скачать", cancelLabel: "Отмена" }))) return;
        setBusy(true);
        setSttPct(0);
        await invoke("stt_download", { model: sttKind() }).finally(() => setSttPct(null));
      }
      await queued();
    } catch (e) {
      setErr(String(e));
    }
    setBusy(false);
  };
  return (
    <Show when={sttMode() !== "off"}>
      <Show when={err() && !busy()}><p class="muted">{err()}</p></Show>
      <Show when={text() === null} fallback={
        <p class="transcript" classList={{ short: sttView() === "short" && !open() }} onClick={(e) => sttView() === "short" && (e.stopPropagation(), setOpen(!open()))}>
          {text() || <span class="muted">Речь не распознана</span>}
        </p>}>
        <Show when={live()?.text} fallback={
        <button class="chip transcribe" classList={{ fail: !!err() }} onClick={(e) => (e.stopPropagation(), run())} disabled={busy()} title={err() || "Расшифровать в текст"}>
          <Show when={busy()} fallback={err() ? <RotateCw size={14} /> : <Captions size={14} />}><LoaderCircle size={14} class="spin" /></Show>
          {busy() ? (sttPct() !== null ? `Модель ${sttPct()}%` : `Распознаю… ${live()?.pct || ""}${live()?.pct ? "%" : ""}`) : err() ? "Не вышло, ещё раз" : "В текст"}
          <Show when={busy() && sttPct() !== null}><i style={{ width: `${sttPct()}%` }} /></Show>
        </button>}>
          <p class="transcript">{live()!.text} <LoaderCircle size={12} class="spin" /></p>
        </Show>
      </Show>
    </Show>
  );
}

function Circle(p: { src: string }) {
  let v!: HTMLVideoElement;
  // Autoplays muted in a loop (§8.2); a click plays it with sound from the start.
  const click = () => {
    if (v.muted) {
      v.muted = false;
      v.loop = false;
      v.currentTime = 0;
      v.play();
    } else v.paused ? v.play() : v.pause();
  };
  return <video ref={v} class="circle" src={p.src} autoplay muted loop playsinline onClick={click} onEnded={() => { v.muted = true; v.loop = true; v.play(); }} />;
}
