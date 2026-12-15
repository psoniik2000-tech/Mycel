import { batch, createEffect, createMemo, createRenderEffect, createSignal, For, Index, Match, on, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ask, message, open, save, save as saveFile } from "@tauri-apps/plugin-dialog";
import { getCurrent, onOpenUrl } from "@tauri-apps/plugin-deep-link";
import {
  ArrowLeft, Bell, BellOff, EllipsisVertical, Camera, Check, CheckCheck, ChevronDown, ChevronUp, CircleCheck, Clock, Contact, Copy, Forward, Hash, Link, Lock as LockIcon, LogOut, MessageCircle, Mic, MicOff, Paperclip, Pencil, Phone, PhoneMissed, PhoneOff, Pin, PinOff, Plus, Reply, Search, Send,
  Settings, ShieldAlert, Smile, ShieldCheck, Trash2, UserMinus, UserPlus, ScreenShare, ScreenShareOff, Users, Video, VideoOff, X, ChevronRight, Database, Layers, Monitor, Palette, Wifi, Archive, ArchiveRestore, Smartphone, Timer, SwitchCamera,
  Eye, EyeOff, ChartBar, Menu, Moon, Keyboard as KeyboardIcon, KeyboardOff, SquarePen, Image as ImageIcon, File as FileIcon,
} from "lucide-solid";
import { SettingsShell } from "./settings-shell";
import { appearanceSync, type Look, lookValue, parseLook } from "./appearance-sync";
import { chooseProfilePhoto, photoUrl, useProfilePhoto } from "./profile-photo";
import { useComposerIme } from "./composer-ime";
import { useFolders } from "./folders";
import { type Poll, PollCard, PollDialog } from "./poll";
import logo from "../app-icon.svg";
import { dismissAlerts, messageAlert, type MessageAlert, Toast, toast } from "./toast";
import { createMutable } from "solid-js/store";
import { label, Media, MediaView, setMediaScope, setSttKind, setSttMode, setSttView, sttKind, sttMb, sttMode, sttView } from "./media";
import { Album, albums } from "./album";
import { Shot, useBack, Viewer } from "./viewer";
import { EMOJI, emojiOnly, recentEmoji, useEmoji } from "./emoji";
import { Emoji, LargeEmoji, rich, richLinks, followWebLink } from "./rich";
import { webLink } from "./web-links";
import { recoveryKind, singleFlight } from "./recovery";
import { Picker, Sticker } from "./stickers";
import { analyzeVoice, record, recordNative, Recording } from "./capture";
import { CallMedia, camError, Peer, ring } from "./call";
import { Signal, VoiceSettings } from "./voice";
import { groupTitle, mode, ModeChoice, ModeSettings, setMode, simple, SIMPLE_NAME } from "./simple";
import { Appearance, msgSize } from "./look";
import { motionEnabled, lingering } from "./motion";
import { messageSound, playSendSound, prepareSendSound, setMessageSound } from "./message-sound";
import { accountLabel, Accounts, clearUsernames, DirSearch, JoinGroup, joinLink, keepRegistered, NewGroup, QuickStart, refreshRegistration, server, SpaceRows, Username, UsernameBanner, UsernameSettings, withBox, withServer } from "./directory";
import { lastSeen, PrivacySettings } from "./privacy";
import { mentionIds, mentionText, useMention } from "./mention";
import { ForwardList } from "./forward";

// status (own messages, §7.4): 0 ⏱ sending, 1 ✓ some member has it, 2 ✓✓ at least one other account read it.
type Msg = { id: string; author: string; authorName?: string | null; mine: boolean; text: string; sticker?: string | null; ts: number; status: number; media: Media | null; call: CallView | null;
  reply: { id: string; author: string; text: string } | null; edited: boolean; pinned: boolean;
  reactions: [string, string[]][];
  voicePlayed?: boolean;
  // ttl: seconds after ts it disappears (0 = never); fwd: «Переслано от …»; service: a line like «X включил(а) автоудаление».
  ttl: number; fwd: string | null; service: boolean;
  // The page's card, fetched by the sender; image = WebP bytes.
  link?: { url: string; title: string; desc: string; image: number[] | null } | null; poll?: Poll | null };
type CallView = { id: string; video: boolean; author: string; chat: string; mine: boolean; ts: number; duration_ms: number | null; missed: boolean; active: boolean };
// chat: "" = the space chat (group call), else the 1:1 partner's id.
type CallSignal = { id: string; space: string; action: "offer" | "accept" | "reject" | "end"; video: boolean; own: boolean; ring: boolean; author: string; name: string; device: string; chat: string; ts: number };
type CallSession = { id: string; waiting_ms: number | null };
const CALL_WAIT_MS = 180_000;
type Active = { id: string; space: string; video: boolean; started: number; peers: string[]; chat: string; rejectedInvite?: CallSignal };
type Member = { id: string; me: boolean; admin: boolean; owner: boolean; name: string | null; avatar: string; photoRevision?: string | null; color: number | null; link: "direct" | "relay" | null; online: boolean; seen: number | null; hidden: boolean; removed: boolean };
type ChatRow = { id: string; name?: string | null; readOnly?: boolean; last: Msg | null; unread: number; muted: boolean; mention: boolean; pin: number | null; archived: boolean };
type Space = { id: string; name: string; remembered: boolean; archiveOnly?: boolean; profileOwner?: string | null };
type MessageNotification = { space: string; chat: string; message: string };
type Status = { generation?: number; spaces: Space[]; last: string | null; current: string | null; dir: string; in_space: boolean };
type Tab = "chats" | "people" | "groups" | "calls" | "settings";
// What the user came to do, picked before the password (unknown: Onboard offers both).
type How = "create" | "join" | "password";

const time = (ts: number) => new Date(ts).toLocaleTimeString("ru", { hour: "2-digit", minute: "2-digit" });
/** A context menu at the pointer, kept on screen; it grows out of that point. */
const at = (p: { x: number; y: number }, w: number, h: number) => {
  const left = Math.max(8, Math.min(p.x, innerWidth - w - 8)), top = Math.max(8, Math.min(p.y, innerHeight - h - 8));
  return { left: `${left}px`, top: `${top}px`, "transform-origin": `${p.x - left}px ${p.y - top}px` };
};

/** Chat list time, as in Telegram: today the time, this week the weekday, older the date. */
const when = (ts: number) => {
  const d = new Date(ts), now = new Date();
  if (d.toDateString() === now.toDateString()) return time(ts);
  if (now.getTime() - ts < 6 * 86_400_000) return d.toLocaleDateString("ru", { weekday: "short" }).replace(/^./, (c) => c.toUpperCase());
  return d.toLocaleDateString("ru", { day: "2-digit", month: "2-digit", year: d.getFullYear() === now.getFullYear() ? undefined : "2-digit" });
};
const hue = (id: string) => parseInt(id.slice(0, 4), 16) % 360;
// Avatar colors a member can pick (profile `color` is an index here).
const PALETTE = [210, 0, 25, 45, 130, 175, 265, 320];
const PALETTE_LABELS = ["Синий", "Красный", "Оранжевый", "Жёлтый", "Зелёный", "Бирюзовый", "Фиолетовый", "Розовый"];
// Members with their profiles, for names and avatars everywhere.
const [people, setPeople] = createSignal<Member[]>([]);
const memberOf = (id: string) => people().find((m) => m.id === id);
const nameOf = (id: string) => memberOf(id)?.name ?? (simple() ? "Участник" : `Участник ${id}`);
const authorName = (m: Msg) => memberOf(m.author)?.name || m.authorName || "Собеседник";
// The open space: the personal one has no common chat, in any other it is the group's chat.
const [openName, setOpenName] = createSignal("");
const personal = () => openName() === SIMPLE_NAME;
const groupName = () => groupTitle(openName());
// Last message of each group left during this run, for its row in the chat list.
// shortcut: only the open space's database is readable and message text stays out of plain storage,
// so after a restart a group row has no preview until visited; needs the backend to read closed spaces.
const lastMsg = new Map<string, { text: string; ts: number }>();
const colorOf = (id: string) => {
  const c = memberOf(id)?.color;
  return c == null ? hue(id) : PALETTE[c % PALETTE.length];
};
const initials = (id: string) => {
  const m = memberOf(id);
  return m?.avatar || (m?.name ? m.name.trim().split(/\s+/).slice(0, 2).map((w) => [...w][0]).join("").toUpperCase() : id.slice(0, 2).toUpperCase());
};
/** Any thrown value as readable text: string, Error, or a plugin's `{ message }` object. */
const errText = (e: unknown): string =>
  typeof e === "string" ? e : e instanceof Error ? e.message : typeof (e as any)?.message === "string" ? (e as any).message : JSON.stringify(e);
// Own message still ⏱ after 2 minutes: shown as «Не отправлено» (a shortcut: the core keeps retrying on its own).
const [now, setNow] = createSignal(Date.now());
setInterval(() => setNow(Date.now()), 15_000);
const android = /Android/.test(navigator.userAgent);
const windows = /Windows/.test(navigator.userAgent);
const readLocal = (key: string) => { try { return localStorage.getItem(key); } catch { return null; } };
const saveLocal = (key: string, value: string) => { try { localStorage.setItem(key, value); } catch {} };
// Existing installs have two separate keys. These remain a fallback, not a
// source of another profile's synchronized appearance when switching accounts.
const defaultLook: Look = parseLook(`${readLocal("theme") ?? "system"} ${readLocal("accent") ?? "blue"}`)
  ?? { theme: "system", accent: "blue" };
const [incomingSound, setIncomingSound] = createSignal(localStorage.getItem("incomingSound") !== "off");
const vib = (ms: number) => android && void invoke("vibrate", { ms }).catch(() => {});
// n0, relays and the anchor are per space: the key carries the space id (a new space, not yet
// named, uses the bare key).
const sk = (k: string, space?: string | null) => (space ? `${k}:${space}` : k);
// Per-space value, else the old shared one (settings made before 0.1.15 keep working).
const ls = (k: string, space?: string | null) => localStorage.getItem(sk(k, space)) ?? localStorage.getItem(k);
const n0 = (space?: string | null) => ls("n0", space) !== "0";
// This PC is an anchor: its relay URL (Settings → Связь → Якорь). Spaces mode only.
const anchor = (space?: string | null) => (simple() ? null : ls("anchor", space) || null);
// Up to 0.1.17 the anchor switched itself on (UPnP) and held port 3340. Turned off once, unless the
// user had unticked that automation ("0"): then it is their own, and so is spaces mode.
{
  const keys = Object.keys(localStorage).filter((k) => k === "anchor" || k.startsWith("anchor:"));
  if (localStorage.getItem("anchor_auto") !== "0") {
    keys.forEach((k) => localStorage.removeItem(k));
    localStorage.setItem("anchor_auto", "0");
  } else if (!mode() && keys.length) setMode("spaces");
  // 0.2.3: the main server is its own program on port 3340 now; an anchor kept from back then took
  // that port before it (and every time it restarts). Off once more; Settings → Связь turns it on.
  if (!localStorage.getItem("anchor_off_023")) {
    keys.forEach((k) => localStorage.removeItem(k));
    localStorage.setItem("anchor_off_023", "1");
  }
}
// Backup public relays (n0's test servers): used besides the main n0 ones; editable in Settings → Связь.
const DEFAULT_RELAYS = ["https://euc1-1.staging-relay.n0.iroh.link", "https://use1-1.staging-relay.n0.iroh.link"];
const relays = (space?: string | null): string[] => {
  try {
    const v = JSON.parse(ls("relays", space) ?? "null");
    return Array.isArray(v) ? v : DEFAULT_RELAYS;
  } catch {
    return DEFAULT_RELAYS;
  }
};
// Mailbox (Cloudflare Worker, mailbox/README.md) that keeps messages for members who are offline.
// shortcut: one shared default baked into the build; per space if spaces need different ones.
const DEFAULT_MAILBOX = "https://mycel-box.psoniik2000.workers.dev";
const mailbox = () => (localStorage.getItem("mailbox") ?? DEFAULT_MAILBOX) || null;
/** Applies changed connection settings to the open space at once (it reopens). */
const reopen = (id: string) =>
  invoke("unlock", { id, reconfigure: true, name: "", password: null, remember: true, n0: n0(id), anchor: anchor(id), relays: withServer(relays(id)), mailbox: withBox(mailbox()) });
/** Turns this PC's anchor on (relay at the external IP, port 3340) or off; reopens the space. Returns the URL. */
async function setAnchor(id: string, on: boolean): Promise<string> {
  // shortcut: fixed port 3340; a port field when someone needs another one.
  if (on) await invoke("anchor_port_free", { port: 3340 });
  const u = on ? `http://${await invoke<string>("public_ip")}:3340` : "";
  await invoke("unlock", { id, reconfigure: true, name: "", password: null, remember: true, n0: n0(id), anchor: u || null, relays: withServer(relays(id)), mailbox: withBox(mailbox()) });
  u ? localStorage.setItem(sk("anchor", id), u) : localStorage.removeItem(sk("anchor", id));
  return u;
}
// The open space.
let spaceId = "";
// Unsent text per space and chat, kept on this device (storage may be unavailable).
// Who is typing, per chat: an entry lives 5 s after the last signal, or until their message.
type TypingSignal = { space?: string; chat: string; author: string; voice: boolean; done: boolean };
type Typer = { author: string; voice: boolean; at: number };
const [typers, setTypers] = createSignal<Record<string, Typer[]>>({});
const typingTimeouts = new Set<number>();
const clearTyping = () => {
  for (const t of typingTimeouts) clearTimeout(t);
  typingTimeouts.clear();
  setTypers({});
};
const dropTyper = (chat: string, keep: (t: Typer) => boolean) =>
  setTypers((all) => {
    const remaining = (all[chat] ?? []).filter(keep);
    if (remaining.length) return { ...all, [chat]: remaining };
    if (!Object.hasOwn(all, chat)) return all;
    const next = { ...all };
    delete next[chat];
    return next;
  });
const onTyping = (s: TypingSignal) => {
  const at = Date.now();
  dropTyper(s.chat, (t) => t.author !== s.author);
  if (s.done) return;
  setTypers((all) => ({ ...all, [s.chat]: [...(all[s.chat] ?? []), { author: s.author, voice: s.voice, at }] }));
  const id = window.setTimeout(() => {
    typingTimeouts.delete(id);
    dropTyper(s.chat, (t) => t.at !== at);
  }, 5000);
  typingTimeouts.add(id);
};
const typingText = (chat: string) => {
  const t = typers()[chat] ?? [];
  if (!t.length) return "";
  const verb = (v: boolean, many = false) => (v ? (many ? "записывают голосовое…" : "записывает голосовое…") : many ? "печатают…" : "печатает…");
  if (chat) return verb(t[0].voice);
  return `${t.map((x) => nameOf(x.author)).join(", ")} ${verb(t.every((x) => x.voice), t.length > 1)}`;
};

const [draftsChanged, touchDrafts] = createSignal<void>(undefined, { equals: false });
const draftKey = (chat: string) => `draft:${spaceId}:${chat}`;
const getDraft = (key: string) => {
  draftsChanged();
  try {
    return localStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
};
const setDraft = (key: string, text: string) => {
  try {
    text.trim() ? localStorage.setItem(key, text) : localStorage.removeItem(key);
  } catch {
    // not kept
  }
  touchDrafts();
};
/** Drafts are plain text outside the encrypted database: they go with their space. */
const dropDrafts = (space: string) => {
  try {
    Object.keys(localStorage).filter((k) => k.startsWith(`draft:${space}:`)).forEach((k) => localStorage.removeItem(k));
  } catch {
    // nothing stored
  }
};
const clock = (ms: number) => `${Math.floor(ms / 60000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")}`;
const callLabel = (c: CallView) =>
  c.active ? "Идёт звонок"
  : c.missed ? (c.mine ? "Без ответа" : "Пропущенный звонок")
  : `${c.video ? "Видеозвонок" : "Звонок"}, ${clock(c.duration_ms ?? 0)}`;

/** The connection to a member in words (tooltip, ⋮ menu); one who hides their time shows only that. */
const linkText = (m?: Member) => {
  if (!m || m.me) return "личный чат";
  if (m.hidden) return presence(m);
  if (m.link) return m.link === "direct" ? "на связи напрямую" : "на связи через сервер-ретранслятор";
  // Online without a link here: through another device of theirs.
  return m.online ? "в сети" : "не в сети, сообщения дойдут через почтовый ящик";
};

/** Header status in Telegram's words; the link details are in linkText (tooltip, ⋮ menu). */
const presence = (m?: Member) => (!m || m.me ? "личный чат" : m.online ? "в сети" : lastSeen(m.seen, m.hidden));

function Avatar(p: { id: string; onClick?: () => void; dot?: boolean }) {
  const m = () => memberOf(p.id);
  const photo = useProfilePhoto(() => spaceId, () => p.id, () => m()?.photoRevision);
  return (
    <div class="avatar" classList={{ link: !!p.onClick }} style={{ background: `hsl(${colorOf(p.id)} 45% 55%)` }}
      aria-hidden={p.onClick ? undefined : "true"} role={p.onClick ? "button" : undefined}
      tabindex={p.onClick ? "0" : undefined} aria-label={p.onClick ? `Открыть контакт: ${nameOf(p.id)}` : undefined}
      onClick={(e) => p.onClick && (e.stopPropagation(), p.onClick())}
      onKeyDown={(e) => {
        if (p.onClick && (e.key === "Enter" || e.key === " ")) {
          e.preventDefault();
          e.stopPropagation();
          p.onClick();
        }
      }}>
      <Show when={photo()} fallback={initials(p.id)}>
        <img class="avatar-photo" src={photo()} decoding="async" alt="" />
      </Show>
      <Show when={p.dot && !m()?.me && m()?.online}><i class={`link-dot ${m()?.link ?? "direct"}`} title={linkText(m())} /></Show>
    </div>
  );
}

// Name and avatar letter/color: asked on first entry, changed in Settings.
/** Settings → Devices (§4.4): this account's devices; the first one links and unlinks the others. */
function Devices() {
  const [list, setList] = createSignal<{ id: string; me: boolean; root: boolean }[]>([]);
  const [inv, setInv] = createSignal<{ link: string; svg: string }>();
  const [err, setErr] = createSignal("");
  const load = () => invoke<{ id: string; me: boolean; root: boolean }[]>("devices").then(setList, (e) => setErr(errText(e)));
  load();
  const amRoot = () => list().some((d) => d.me && d.root);
  const link = async () => {
    setErr("");
    try {
      setInv(await invoke<{ link: string; svg: string }>("device_invite"));
    } catch (e) {
      setErr(errText(e));
    }
  };
  const unlink = async (id: string) => {
    if (!(await ask("Отвязать устройство? Оно перестанет получать ваши чаты", { title: "Устройства", okLabel: "Отвязать", cancelLabel: "Отмена" }))) return;
    await invoke("unlink_device", { id }).catch((e) => setErr(errText(e)));
    load();
  };
  return (
    <>
      <h3>Устройства</h3>
      <For each={list()}>
        {(d) => (
          <div class="row">
            <span>{d.me ? "Это устройство" : `Устройство ${d.id.slice(0, 8)}`}{d.root ? " · основное" : ""}</span>
            <Show when={amRoot() && !d.me}>
              <button onClick={() => unlink(d.id)}><Trash2 size={16} /> Отвязать</button>
            </Show>
          </div>
        )}
      </For>
      <Show when={amRoot()} fallback={<Show when={list().length}><p class="muted">Новый QR или ссылку можно создать на устройстве с пометкой «основное».</p></Show>}>
        <button onClick={link}><Plus size={18} /> Добавить устройство</button>
      </Show>
      <Show when={inv()}>
        <div class="card invite">
          <div class="qr" innerHTML={inv()!.svg} />
          <p class="muted small">На новом устройстве установите Mycel, нажмите «Войти по QR или ссылке» и отсканируйте этот QR или вставьте ссылку. Ссылка одноразовая</p>
          <code class="path">{inv()!.link}</code>
          <button onClick={() => navigator.clipboard.writeText(inv()!.link)}><Copy size={18} /> Копировать</button>
        </div>
      </Show>
      <Show when={err()}><p class="error">{err()}</p></Show>
    </>
  );
}

function ProfileForm(p: { submit: string; onDone?: () => void }) {
  const scope = spaceId;
  const me = () => people().find((m) => m.me);
  const [name, setName] = createSignal(me()?.name ?? "");
  const [avatar, setAvatar] = createSignal(me()?.avatar ?? "");
  const [color, setColor] = createSignal(me()?.color ?? Math.floor(Math.random() * PALETTE.length));
  const [err, setErr] = createSignal("");
  const [saved, setSaved] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [preparing, setPreparing] = createSignal(false);
  const [picked, setPicked] = createSignal<Uint8Array<ArrayBuffer> | null>();
  const [preview, setPreview] = createSignal("");
  const existing = useProfilePhoto(() => scope, () => me()?.id ?? "", () => me()?.photoRevision);
  const picture = () => picked() === undefined ? existing() : preview();
  let input!: HTMLInputElement;
  let mounted = true, choice = 0, savedTimer = 0;
  const isCurrent = () => mounted && scope === spaceId;
  onCleanup(() => { mounted = false; clearTimeout(savedTimer); });
  createEffect(() => {
    const data = picked();
    const url = data ? photoUrl(data) : "";
    setPreview(url);
    if (url) onCleanup(() => URL.revokeObjectURL(url));
  });
  const choose = async () => {
    const file = input.files?.[0];
    input.value = "";
    if (!file || busy()) return;
    const ticket = ++choice;
    setPreparing(true);
    setSaved(false);
    setErr("");
    try {
      const bytes = await chooseProfilePhoto(file, scope);
      if (isCurrent() && ticket === choice) setPicked(bytes);
    } catch (e) {
      if (isCurrent() && ticket === choice) setErr(errText(e));
    } finally {
      if (isCurrent() && ticket === choice) setPreparing(false);
    }
  };
  const save = async (e: Event) => {
    e.preventDefault();
    if (!isCurrent() || busy() || preparing()) return;
    setBusy(true);
    setErr("");
    const data = picked();
    try {
      await invoke("set_profile", { space: scope, name: name().trim(), avatar: avatar().trim(), color: color(),
        photo: data === undefined ? undefined : data === null ? { action: "remove" } : { action: "set", bytes: Array.from(data) },
      });
      const members = await invoke<Member[]>("members");
      if (isCurrent()) {
        setPeople(members);
        setPicked(undefined);
        setSaved(true);
        clearTimeout(savedTimer);
        savedTimer = window.setTimeout(() => setSaved(false), 1500);
        p.onDone?.();
      }
    } catch (e) {
      if (isCurrent()) setErr(errText(e));
    } finally {
      if (isCurrent()) setBusy(false);
    }
  };
  const letter = () => avatar().trim() || name().trim().split(/\s+/).slice(0, 2).map((w) => [...w][0] ?? "").join("").toUpperCase() || "?";
  return (
    <form class="profile" onSubmit={save}>
      <div class="profile-top">
        <div class="avatar big" style={{ background: `hsl(${PALETTE[color()]} 45% 55%)` }}>
          <Show when={picture()} fallback={letter()}><img class="avatar-photo" src={picture()} alt="Фото профиля" /></Show>
        </div>
        <input aria-label="Ваше имя" placeholder="Ваше имя" maxLength={64} value={name()} onInput={(e) => setName(e.currentTarget.value)} />
      </div>
      <div class="actions profile-photo-actions">
        <button type="button" disabled={busy() || preparing()} onClick={() => input.click()}>
          <Camera size={18} aria-hidden="true" />{preparing() ? "Подготавливаем…" : "Выбрать фото профиля"}
        </button>
        <input ref={input} type="file" hidden accept="image/jpeg,image/png,image/webp" aria-label="Файл фото профиля" onChange={() => void choose()} />
        <Show when={picked() || (picked() === undefined && me()?.photoRevision)}>
          <button type="button" disabled={busy() || preparing()} onClick={() => {
            ++choice;
            setPicked(me()?.photoRevision ? null : undefined);
            setErr("");
            setSaved(false);
          }}><Trash2 size={16} aria-hidden="true" /> Убрать фото</button>
        </Show>
      </div>
      <p class="muted small">JPEG, PNG или WebP до 8 МБ. Mycel обрежет фото по центру и отправит контактам только уменьшенную копию без метаданных.</p>
      <div class="swatches">
        <For each={PALETTE}>
          {(h, i) => <button type="button" class="swatch" classList={{ active: color() === i() }} style={{ background: `hsl(${h} 45% 55%)` }}
            onClick={() => setColor(i())} aria-pressed={color() === i()} aria-label={`Цвет аватара: ${PALETTE_LABELS[i()]}`} title={PALETTE_LABELS[i()]} />}
        </For>
        <input class="letter" placeholder="Буква" aria-label="Буква или эмодзи на аватаре" maxLength={2} value={avatar()} onInput={(e) => setAvatar(e.currentTarget.value)}
          title="Буква или эмодзи на аватаре (пусто — инициалы)" />
      </div>
      <Show when={err()}><p class="error" role="alert">{err()}</p></Show>
      <button class="primary" aria-label="Сохранить профиль" disabled={!name().trim() || busy() || preparing()}>{busy() ? "Сохраняем…" : saved() ? "Сохранено" : p.submit}</button>
    </form>
  );
}

// shortcut: 🟡 (Tor / LAN only) needs those transports (phase 4); for now online = ≥1 open peer connection.
function NetDot(p: { n: number }) {
  return (
    <span class="net" title={p.n ? `Подключено участников: ${p.n}` : "Никого не найдено, сообщения ждут в очереди"}>
      <i classList={{ on: p.n > 0 }} />
      {p.n ? `На связи · ${p.n}` : "Нет связи"}
    </span>
  );
}

/** One back entry for a temporary layer, before popping the chat underneath. */
function BackLayer(p: { close: () => void }) {
  useBack(() => p.close());
  return null;
}

/** Buttons retain their native activation; arrow keys and Tab stay in a popover. */
function menuKeys(e: KeyboardEvent) {
  if (!["Tab", "Home", "End", "ArrowUp", "ArrowDown"].includes(e.key)) return;
  const elements = Array.from((e.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>("button:not(:disabled)"))
    .filter((b) => !!b.getClientRects().length);
  if (!elements.length) return;
  e.preventDefault();
  e.stopPropagation();
  const current = elements.indexOf(document.activeElement as HTMLButtonElement);
  const delta = e.key === "ArrowUp" || (e.key === "Tab" && e.shiftKey) ? -1 : 1;
  const index = e.key === "Home" ? 0 : e.key === "End" ? elements.length - 1
    : (current + delta + elements.length) % elements.length;
  elements[index].focus();
}


export default function App() {
  const [status, setStatus] = createSignal<Status>();
  // lock: the password of `space` (none = a new space); spaces: the list (empty on first start: just create / join).
  const [stage, setStage] = createSignal<"spaces" | "choose" | "opening" | "lock" | "onboard" | "main">();
  const [draft, setDraft] = createSignal<string>();
  const [space, setSpace] = createSignal<Space>();
  const [returnTo, setReturnTo] = createSignal<Space>();
  const [canceling, setCanceling] = createSignal(false);
  const [unlockError, setUnlockError] = createSignal("");
  const [how, setHow] = createSignal<How>();
  const [invite, setInvite] = createSignal("");
  const [restoring, setRestoring] = createSignal(false);
  const [incoming, setIncoming] = createSignal<CallSignal>();
  const [pendingAnswer, setPendingAnswer] = createSignal<CallSignal>();
  const [pendingNotification, setPendingNotification] = createSignal<MessageNotification>();
  if (windows) createEffect(() => {
    const enabled = incomingSound();
    localStorage.setItem("incomingSound", enabled ? "on" : "off");
    void invoke("set_notification_sound", { enabled }).catch(() => {});
  });
  if (android) {
    createEffect(() => stage() !== "main" && dismissAlerts());
    onMount(() => {
      const shown = listen<MessageAlert>("message-alert", ({ payload }) => {
        if (stage() !== "main" || document.hidden || status()?.current !== payload.space
          || status()?.spaces.find((s) => s.id === payload.space)?.archiveOnly) return;
        messageAlert(payload, () => setPendingNotification({ space: payload.space, chat: payload.chat, message: payload.message }));
      });
      const removed = listen<[string, string]>("dismiss-alert", ({ payload }) => dismissAlerts(payload[0], undefined, payload[1]));
      const hide = () => document.hidden && dismissAlerts();
      document.addEventListener("visibilitychange", hide);
      onCleanup(() => {
        document.removeEventListener("visibilitychange", hide);
        for (const sub of [shown, removed]) void sub.then((stop) => stop()).catch(() => {});
      });
    });
  }
  const [theme, setTheme] = createSignal<string>(defaultLook.theme);
  const [accent, setAccent] = createSignal<string>(defaultLook.accent);
  createEffect(on([theme, accent], ([themeValue, accentValue], before) => {
    const root = document.documentElement;
    // One palette change shouldn't create and blend a transition for every
    // button and message. Ordinary hover/focus motion is unchanged.
    if (before) root.dataset.paletteChange = "";
    root.dataset.theme = themeValue;
    if (accentValue === "amber") delete root.dataset.accent;
    else root.dataset.accent = accentValue;
    if (!before) return;
    let next = requestAnimationFrame(() => {
      next = requestAnimationFrame(() => delete root.dataset.paletteChange);
    });
    onCleanup(() => cancelAnimationFrame(next));
  }));
  onCleanup(() => delete document.documentElement.dataset.paletteChange);
  let refreshTicket = 0;
  const refresh = async () => {
    const ticket = ++refreshTicket;
    const s = await invoke<Status>("status");
    if (ticket !== refreshTicket && status()) return status()!;
    if (spaceId !== (s.current ?? "")) {
      clearUsernames();
      clearTyping();
      dismissAlerts();
      setPeople([]);
      const next = s.current;
      setMediaScope(next ?? "");
      setIncoming((c) => c?.space === next ? c : undefined);
    }
    spaceId = s.current ?? "";
    setStatus(s);
    return s;
  };
  const showOpened = (s: Status, inSpace: boolean) => {
    setStage(inSpace ? "main" : "onboard");
    if (inSpace) {
      setDraft(undefined);
      setReturnTo(undefined);
      if (!s.spaces.find((x) => x.id === s.current)?.archiveOnly) keepRegistered(spaceId);
    }
  };
  const opened = async (inSpace: boolean) => showOpened(await refresh(), inSpace);
  // A WebView can be restored while an Android worker is finishing the very
  // same space. Keep credentials out of JS and never ask for a password for a
  // transient storage/network error. A different account or logout cancels retries.
  const [openingNote, setOpeningNote] = createSignal("");
  const [canRetry, setCanRetry] = createSignal(false);
  let serial = 0, retryTimer = 0;
  let retryOpen: (() => Promise<void>) | undefined;
  const cancelOpening = () => {
    serial++;
    clearTimeout(retryTimer);
    retryOpen = undefined;
    setCanRetry(false);
    setOpeningNote("");
  };
  const resumeOpening = () => {
    if (!document.hidden && stage() === "opening" && canRetry()) void retryOpen?.();
  };
  onMount(() => {
    document.addEventListener("visibilitychange", resumeOpening);
    addEventListener("online", resumeOpening);
    addEventListener("pageshow", resumeOpening);
    onCleanup(() => {
      cancelOpening();
      document.removeEventListener("visibilitychange", resumeOpening);
      removeEventListener("online", resumeOpening);
      removeEventListener("pageshow", resumeOpening);
    });
  });
  const enter = async (sp?: Space, h?: How) => {
    if (sp && stage() === "opening" && space()?.id === sp.id && retryOpen) return retryOpen();
    cancelOpening();
    setSpace(sp);
    setHow(h);
    if (sp?.id !== status()?.current) {
      dismissAlerts();
      setIncoming((c) => c?.space === sp?.id ? c : undefined);
      setPendingAnswer((c) => c?.space === sp?.id ? c : undefined);
      setPendingNotification((n) => n?.space === sp?.id ? n : undefined);
    }
    setUnlockError("");
    if (!sp?.remembered) {
      setStage(!sp && (!h || h === "password") ? "onboard" : "lock");
      return;
    }
    const ticket = serial, generation = status()?.generation;
    const pauses = [350, 900, 1800, 3500];
    let failures = 0;
    setStage("opening");
    const attempt = singleFlight(async () => {
      if (ticket !== serial || stage() !== "opening") return;
      clearTimeout(retryTimer);
      setCanRetry(false);
      try {
        const inSpace = await invoke<boolean>("unlock", { id: sp.id, name: "", password: null, remember: true,
          n0: n0(sp.id), anchor: anchor(sp.id), relays: withServer(relays(sp.id)), mailbox: withBox(mailbox()), generation });
        if (ticket !== serial) return;
        const s = await refresh();
        if (ticket !== serial) return;
        if (s.current !== sp.id || s.generation !== generation) {
          cancelOpening();
          setStage("spaces");
          return;
        }
        cancelOpening();
        showOpened(s, inSpace);
      } catch (e) {
        if (ticket !== serial) return;
        const kind = recoveryKind(errText(e));
        if (kind === "retired") {
          cancelOpening();
          setPendingAnswer(undefined);
          setPendingNotification(undefined);
          await refresh();
          setStage("spaces");
        } else if (kind === "missing" || kind === "password") {
          cancelOpening();
          setUnlockError(kind === "missing" ? "Сохранённый пароль недоступен. Введите пароль ещё раз." : "Пароль не подошёл или данные повреждены. Проверьте пароль.");
          setStage("lock");
        } else {
          const automatic = kind !== "storage" && failures < pauses.length;
          setOpeningNote(kind === "network" ? "Нет соединения. Повторим вход, когда сеть вернётся."
            : kind === "busy" ? automatic ? "Завершаем фоновое обновление…" : "Хранилище пока занято. Повторите попытку."
            : "Не удалось открыть локальные данные. Проверьте доступ к хранилищу.");
          setCanRetry(true);
          if (automatic) retryTimer = window.setTimeout(resumeOpening, pauses[failures++]);
        }
      }
    });
    retryOpen = attempt;
    await attempt();
  };

  const prepareAccount = async (password: string) => {
    const existing = draft() ?? (!status()?.in_space ? status()?.current : undefined);
    if (existing) return existing;
    await invoke("unlock", { id: null, name: SIMPLE_NAME, password, remember: true, n0: n0(), anchor: null, relays: withServer(relays()), mailbox: withBox(mailbox()) });
    const s = await refresh();
    if (!s.current) throw new Error("Не удалось открыть аккаунт");
    setDraft(s.current);
    return s.current;
  };
  const discardDraft = async () => {
    const id = draft();
    if (id) {
      await invoke("remove_space", { id });
      setDraft(undefined);
      await refresh();
    }
  };
  const leave = async () => {
    cancelOpening();
    setPendingAnswer(undefined);
    setPendingNotification(undefined);
    await invoke("close_space", { clearLast: true });
    setPeople([]);
    await refresh();
    setStage("spaces");
  };
  const back = async (id?: string) => {
    cancelOpening();
    setPendingAnswer(undefined);
    setPendingNotification(undefined);
    const previous = returnTo();
    setCanceling(true);
    try {
      if (id && id !== draft()) await invoke("remove_space", { id });
      await discardDraft();
      const s = await refresh();
      if (!previous) {
        if (!s.spaces.length) setMode(null);
        setStage("spaces");
        return;
      }
      setReturnTo(undefined);
      if (s.current === previous.id) setStage("main");
      else {
        const account = s.spaces.find((x) => x.id === previous.id);
        if (account) await enter(account);
        else setStage("spaces");
      }
    } catch (e) {
      await message(errText(e), { title: "Аккаунт", kind: "error" });
    } finally {
      setCanceling(false);
    }
  };
  const start = async () => {
    const s = await refresh();
    if (s.current) return showOpened(s, s.in_space);
    const last = s.spaces.find((x) => x.id === s.last);
    if (last) return enter(last);
    setStage("spaces");
  };
  createEffect(on([stage, () => status()?.current, pendingNotification], ([page, current, notification]) => {
    if (!notification || (page !== "spaces" && (page !== "main" || current === notification.space))) return;
    const accounts = status()?.spaces ?? [];
    const target = accounts.find((account) => account.id === notification.space);
    if (target) {
      setReturnTo(accounts.find((account) => account.id === current));
      void enter(target);
    }
  }));
  let receivedNotificationLink = false;
  const invited = async (urls: string[] | null, launch = false) => {
    const notification = urls?.find((u) => /^mycel:\/\/notification\/?\?/.test(u));
    if (notification) {
      if (launch && receivedNotificationLink) return;
      const params = new URL(notification).searchParams;
      const target = status()?.spaces.find((account) => account.id === params.get("space"));
      const chat = params.get("chat"), message = params.get("message");
      if (!target || target.archiveOnly || chat === null || !/^(?:[0-9a-f]{8})?$/.test(chat)
        || !message || !/^[0-9a-f]{64}$/.test(message)) return;
      receivedNotificationLink = true;
      setPendingNotification({ space: target.id, chat, message });
      return;
    }
    // A join link only fills in the field: joining stays a button press.
    const url = urls?.find((u) => u.startsWith("mycel://join/") || u.startsWith("mycel://contact/"));
    // Android may hand the launch link over again later: a used one is skipped.
    if (!url || url === localStorage.getItem("joined")) return;
    // A contact link (§4.2) adds a chat to the open space, nothing closes.
    if (stage() === "main" && url.startsWith("mycel://contact/") && !status()?.spaces.find((x) => x.id === spaceId)?.archiveOnly) {
      if (!(await ask("Добавить этот контакт?", { title: "Контакт", okLabel: "Добавить", cancelLabel: "Отмена" }))) return;
      localStorage.setItem("joined", url);
      return invoke("join", { link: url }).catch((e) => message(errText(e), { title: "Контакт", kind: "error" }));
    }
    if (stage() === "main") {
      const q = simple()
        ? "Принять приглашение? Откроется новая группа, вернуться к нынешним чатам можно из списка чатов"
        : "Вступить в другое пространство по этой ссылке? Нынешнее закроется, вернуться в него можно из списка пространств";
      if (!(await ask(q, { title: "Приглашение", okLabel: "Принять", cancelLabel: "Отмена" }))) return;
      await leave();
    }
    setInvite(url);
    if (stage() === "onboard" && status()?.current && !status()?.in_space) setHow("join");
    else enter(undefined, "join");
  };
  // The incoming call belongs to the account that received the offer, even if Main remounts.
  const handledCalls = new Set<string>();
  const endedCalls = new Map<string, number>();
  const onCall = (c: CallSignal) => {
    const key = c.space + c.id;
    const device = key + c.device;
    if (c.action === "end") endedCalls.set(device, Math.max(c.ts, endedCalls.get(device) ?? 0));
    if (c.own && (c.action === "offer" || c.action === "accept")) handledCalls.add(key);
    const dismiss = (call?: CallSignal) => call?.id === c.id && call.space === c.space
      && (c.own && c.action === "accept" || c.action === "end" && call.device === c.device);
    if (dismiss(incoming())) setIncoming(undefined);
    if (dismiss(pendingAnswer())) setPendingAnswer(undefined);
    if (c.action === "offer" && c.ring && !active() && !callStarting && !pendingAnswer()
        && !handledCalls.has(key) && c.ts > (endedCalls.get(device) ?? 0)
        && Date.now() - c.ts < CALL_WAIT_MS && !incoming()) setIncoming(c);
  };
  const answerIncoming = async (c: CallSignal) => {
    const s = status();
    const target = s?.spaces.find((account) => account.id === c.space);
    if (!target || target.archiveOnly) {
      setIncoming(undefined);
      return message("Аккаунт входящего звонка недоступен.", { title: "Звонок", kind: "error" });
    }
    handledCalls.add(c.space + c.id);
    setIncoming(undefined);
    setPendingAnswer(c);
    if (stage() !== "main" || s?.current !== target.id) {
      setReturnTo(s?.spaces.find((account) => account.id === s?.current));
      await enter(target);
    }
  };
  const rejectIncoming = (c: CallSignal) => {
    handledCalls.add(c.space + c.id);
    setIncoming(undefined);
    if (status()?.current === c.space) void invoke("call_reject", { id: c.id, space: c.space }).catch(() => {});
  };
  onMount(() => {
    const autoCheck = () => { if (autoUpdate()) checkUpdate().then(setRelease, () => {}); };
    autoCheck();
    const daily = setInterval(autoCheck, 86_400_000);
    onCleanup(() => clearInterval(daily));
    const ready = start();
    const subscribed = onOpenUrl((urls) => ready.then(() => invited(urls)));
    onCleanup(() => void subscribed.then((unlisten) => unlisten()).catch(() => {}));
    void Promise.all([ready, subscribed]).then(() => getCurrent()).then((urls) => invited(urls, true));
  });
  onMount(() => {
    const subscribed = listen<CallSignal>("call", (e) => onCall(e.payload));
    const timer = setInterval(() => {
      const c = incoming();
      if (!c) return;
      if (Date.now() - c.ts >= CALL_WAIT_MS) setIncoming(undefined);
      else if (status()?.current === c.space) {
        invoke<boolean>("call_answered_elsewhere", { space: c.space }).then((answered) => {
          if (answered && incoming() === c) setIncoming(undefined);
        }).catch(() => {});
      }
    }, 3000);
    onCleanup(() => {
      clearInterval(timer);
      void subscribed.then((unlisten) => unlisten()).catch(() => {});
    });
  });
  return (
    <Show when={status()}>
      {(s) => (
        <>
        <Toast />
        <Switch>
          <Match when={stage() === "choose" ||(stage() === "spaces" && !s().spaces.length && !mode())}>
            <ModeChoice onSimple={() => enter()} onPassword={() => enter(undefined, "password")} onSpaces={() => enter(undefined, "create")} onJoin={() => enter(undefined, "join")} onRestore={() => setRestoring(true)}
              onCancel={returnTo() ? () => void back() : undefined} />
            <Show when={restoring()}><Restore onClose={() => setRestoring(false)} /></Show>
          </Match>
          <Match when={stage() === "spaces"}>
            <Spaces spaces={s().spaces} onOpen={enter} onNew={(h) => enter(undefined, h)} onRemoved={refresh} />
          </Match>
          <Match when={stage() === "opening"}>
            <div class="center access-screen">
              <section class="access-state" aria-busy={!canRetry()}>
                <img src={logo} class="logo" alt="" />
                <h1>Mycel</h1>
                <p role="status" aria-live="polite">{openingNote() || "Открываем аккаунт…"}</p>
                <Show when={canRetry()} fallback={<span class="progress-ring" aria-hidden="true" />}>
                  <button class="primary" onClick={() => void retryOpen?.()}>Повторить</button>
                  <button class="link" onClick={() => returnTo() ? back() : leave()}>К аккаунтам</button>
                </Show>
              </section>
            </div>
          </Match>
          <Match when={stage() === "lock"}>
            <Lock space={space()} how={how()} link={invite()} count={s().spaces.length} onDone={opened} canceling={canceling()} unlockError={unlockError()}
              onBack={() => back()} onRemoved={async () => { await refresh(); await back(); }} />
          </Match>
          <Match when={stage() === "onboard"}>
            <Onboard how={how()} setHow={setHow} link={invite()} setLink={setInvite} onDone={() => opened(true)}
              prepareAccount={prepareAccount} discardDraft={discardDraft}
              onCancel={() => back(!space() && !s().in_space ? s().current ?? undefined : undefined)} canceling={canceling()} />
          </Match>
          <Match when={stage() === "main" && s().spaces.find((x) => x.id === s().current)}>
            {(sp) => /* Another space is another node: Main starts over (chats, messages, listeners). */ <Show when={sp().id} keyed>{(_) => <Main dir={s().dir} theme={theme()} setTheme={setTheme} accent={accent()} setAccent={setAccent} space={sp()} spaces={s().spaces} onLeave={leave} refresh={refresh} onRecover={async () => {
                const previous = status();
                if (stage() !== "main" || !previous?.current) return;
                const next = await refresh();
                if (stage() !== "main" || next.current) return;
                const account = next.spaces.find((a) => a.id === previous.current);
                if (account && next.last === account.id && next.generation === previous.generation) await enter(account);
                else setStage("spaces");
              }}
              onEnter={(id) => { const next = s().spaces.find((x) => x.id === id); if (next) { setReturnTo(sp()); enter(next); } }}
              pendingAnswer={pendingAnswer()} onAnswerHandled={() => setPendingAnswer(undefined)}
              pendingNotification={pendingNotification()} onNotificationHandled={() => setPendingNotification(undefined)}
              onAdd={() => { setReturnTo(sp()); setInvite(""); setStage("choose"); }} />}</Show>}
          </Match>
        </Switch>
        <Show when={stage() === "main" && incoming()} keyed>
          {(c) => <Incoming c={c} account={s().spaces.find((x) => x.id === c.space)?.name} onAccept={() => void answerIncoming(c)} onReject={() => rejectIncoming(c)} />}
        </Show>
        </>
      )}
    </Show>
  );
}

function Lock(p: { space?: Space; how?: How; link: string; count: number; onDone: (inSpace: boolean) => Promise<void>; onBack: () => void; onRemoved: () => void; canceling: boolean; unlockError: string }) {
  const [forgot, setForgot] = createSignal(false);
  // A new space joined by anything but a contact link is a group, not the personal one.
  const group = p.how === "join" && !p.link.startsWith("mycel://contact/");
  const defaultName = simple() && !group && p.how !== "create" ? SIMPLE_NAME : p.count ? `Пространство ${p.count + 1}` : "Моё пространство";
  const [name, setName] = createSignal(defaultName);
  const [pw, setPw] = createSignal("");
  const [pw2, setPw2] = createSignal("");
  const [remember, setRemember] = createSignal(true);
  const [err, setErr] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const exists = () => !!p.space;
  const joining = () => !exists() && p.how === "join";
  const [revealed, setRevealed] = createSignal(false);
  const submit = async (e: Event) => {
    e.preventDefault();
    if (busy() || p.canceling) return;
    if (!exists() && !joining() && !name().trim()) return setErr("Введите название");
    if (!exists() && pw() !== pw2()) return setErr("Пароли не совпадают");
    if (!pw()) return setErr("Введите пароль");
    setBusy(true);
    setErr("");
    try {
      await p.onDone(await invoke<boolean>("unlock", { id: p.space?.id ?? null, name: name().trim() || defaultName, password: pw(), remember: remember(), n0: n0(p.space?.id), anchor: anchor(p.space?.id), relays: withServer(relays(p.space?.id)), mailbox: withBox(mailbox()) }));
    } catch (e) {
      const detail = errText(e);
      setErr(recoveryKind(detail) === "password" ? "Неверный пароль или повреждённая база данных"
        : recoveryKind(detail) === "busy" ? "Хранилище пока занято. Повторите попытку." : detail);
    }
    setBusy(false);
  };
  return (
    <div class="center access-screen">
      <form class="card intro access-card" onSubmit={submit} aria-labelledby="access-title">
        <img src={logo} class="logo" alt="" />
        <h1 id="access-title">{simple() ? exists() ? "Вход в Mycel" : "Mycel" : p.space?.name ?? (joining() ? "Вступить по ссылке" : "Новое пространство")}</h1>
        <p class="muted">
          {exists() ? "Введите пароль от переписки на этом устройстве."
            : `Придумайте пароль: им шифруются все данные на этом устройстве${joining() ? ". Ссылку-приглашение вставите на следующем шаге" : p.how === "password" ? ". Пароль аккаунта введёте на следующем шаге" : ""}`}
        </p>
        <Show when={!exists() && !joining() && (!simple() || p.how === "create")}>
          <input placeholder="Название (видно только вам)" maxLength={64} value={name()} onInput={(e) => setName(e.currentTarget.value)} />
        </Show>
        <div class="password-field">
          <input id="space-password" type={revealed() ? "text" : "password"} aria-label="Пароль" autocomplete={exists() ? "current-password" : "new-password"}
            placeholder="Пароль" value={pw()} onInput={(e) => setPw(e.currentTarget.value)} autofocus />
          <button type="button" class="icon" aria-controls="space-password" aria-label={revealed() ? "Скрыть пароль" : "Показать пароль"}
            aria-pressed={revealed()} onClick={() => setRevealed(!revealed())}>{revealed() ? <EyeOff size={20} /> : <Eye size={20} />}</button>
        </div>
        <Show when={!exists()}>
          <input type="password" autocomplete="new-password" aria-label="Повторите пароль" placeholder="Повторите пароль" value={pw2()} onInput={(e) => setPw2(e.currentTarget.value)} />
        </Show>
        <label class="check">
          <input type="checkbox" checked={remember()} onChange={(e) => setRemember(e.currentTarget.checked)} />
          Запомнить на этом устройстве
        </label>
        <Show when={err() || p.unlockError}><p class="error" role="alert">{err() || p.unlockError}</p></Show>
        <button class="primary" disabled={busy() || p.canceling}>{busy() ? "Открываем…" : exists() ? "Открыть" : "Продолжить"}</button>
        <button class="link access-back" type="button" disabled={busy() || p.canceling} onClick={p.onBack}><ArrowLeft size={18} /> Назад</button>
        <Show when={exists()}>
          <button type="button" class="link" disabled={busy() || p.canceling} onClick={() => setForgot(true)}>Забыли пароль?</button>
        </Show>
      </form>
      <Show when={forgot() && p.space}>
        {(s) => <RemoveSpace space={s()} forgot onClose={() => setForgot(false)} onDone={p.onRemoved} />}
      </Show>
    </div>
  );
}

function Spaces(p: { spaces: Space[]; onOpen: (s: Space) => void; onNew: (how: How) => void; onRemoved: () => void }) {
  const [del, setDel] = createSignal<Space>();
  const [restore, setRestore] = createSignal(false);
  return (
    <div class="center">
      <div class="card intro">
        <img src={logo} class="logo" alt="" />
        <h1>{p.spaces.length ? (simple() ? "Чаты и группы" : "Пространства") : "Mycel"}</h1>
        <Show when={!p.spaces.length}>
          <p class="muted">{simple() ? "Начните переписку или вступите в группу по ссылке-приглашению" : "Создайте своё пространство или вступите в существующее по ссылке-приглашению"}</p>
        </Show>
        <For each={p.spaces}>
          {(s) => (
            <div class="actions">
              <button class="grow" onClick={() => p.onOpen(s)}><Hash size={18} /> <span class="ellipsis">{groupTitle(s.name)}{s.archiveOnly ? " · копия" : ""}</span></button>
              <button class="icon" title="Удалить с этого устройства" onClick={() => setDel(s)}><Trash2 size={18} /></button>
            </div>
          )}
        </For>
        <Show when={p.spaces.length}><div class="or"><span>или</span></div></Show>
        <Show when={!simple() || !p.spaces.some((s) => s.name === SIMPLE_NAME && !s.archiveOnly)}>
          <button class="primary" onClick={() => p.onNew("create")}><Plus size={18} /> {simple() ? "Начать" : p.spaces.length ? "Создать новое" : "Создать пространство"}</button>
        </Show>
        <button onClick={() => p.onNew("join")}><Link size={18} /> Вступить по ссылке</button>
        <button class="link" onClick={() => setRestore(true)}>Восстановить из копии</button>
      </div>
      <Show when={restore()}><Restore onClose={() => setRestore(false)} /></Show>
      <Show when={del()}>
        {(s) => <RemoveSpace space={s()} onClose={() => setDel()} onDone={() => (setDel(), p.onRemoved())} />}
      </Show>
    </div>
  );
}

function RemoveSpace(p: { space: Space; account?: boolean; forgot?: boolean; onClose: () => void; onDone: () => void }) {
  const [err, setErr] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const remove = async () => {
    setBusy(true);
    setErr("");
    try {
      await invoke("remove_space", { id: p.space.id });
      dropDrafts(p.space.id);
      localStorage.removeItem(`acct_name:${p.space.id}`);
      localStorage.removeItem(`dir_user:${p.space.id}`);
      p.onDone();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <div class="modal" onClick={(e) => !busy() && e.target === e.currentTarget && p.onClose()}>
      <div class="card dialog">
        <h3>{p.space.archiveOnly ? "Удалить копию переписки с этого устройства?" : p.account ? "Удалить аккаунт с этого устройства?" : `Удалить «${groupTitle(p.space.name)}» с этого устройства?`}</h3>
        <Show when={p.forgot}>
          <p class="muted small">
            Пароль восстановить нельзя: им зашифрована вся переписка на этом устройстве. Можно удалить {simple() ? "эти чаты" : "это пространство"} отсюда и
            начать заново или вступить по приглашению.
          </p>
        </Show>
        <Show when={p.space.archiveOnly} fallback={<Show when={p.account} fallback={<p class="muted small">
          Вся переписка и файлы {simple() ? "этих чатов" : "этого пространства"} на этом устройстве будут стёрты. У других участников всё останется. Вернуться можно
          только по новому приглашению.
        </p>}>
          <p class="muted small">На этом устройстве будут стёрты ключи аккаунта, переписка и файлы. Если это основное устройство, привязать новые устройства к аккаунту больше не получится.</p>
        </Show>}>
          <p class="muted small">Импортированная переписка и файлы в приложении будут удалены.</p>
        </Show>
        <Show when={err()}><p class="error">{err()}</p></Show>
        <div class="actions">
          <button class="danger" disabled={busy()} onClick={remove}>
            <Trash2 size={18} /> Удалить
          </button>
          <button disabled={busy()} onClick={p.onClose}>Отмена</button>
        </div>
      </div>
    </div>
  );
}

// Settings → Вход: password at start, password change.
function AnchorSettings(p: { space: Space }) {
  const [url, setUrl] = createSignal(anchor(p.space.id) ?? "");
  const [state, setState] = createSignal<[boolean, boolean, boolean]>();
  const [msg, setMsg] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const check = async () => {
    setState(undefined);
    setMsg("");
    const st = await invoke<[boolean, boolean, boolean]>("anchor_check");
    setState(st);
    // The relay is not listening: say if someone else holds its port.
    if (!st[2]) await invoke("anchor_port_free", { port: 3340 }).catch((e) => setMsg(errText(e)));
  };
  const apply = async (on: boolean) => {
    setBusy(true);
    setMsg(on ? "Запускаю…" : "");
    try {
      setUrl(await setAnchor(p.space.id, on));
      setMsg("");
      if (on) await check();
    } catch (e) {
      setMsg(errText(e));
    }
    setBusy(false);
  };
  if (url()) check().catch(() => {});
  return (
    <>
      <h3>Якорь</h3>
      <p class="muted">Якорь — это ваш ПК в роли «почтового отделения» для пространства. Он:</p>
      <ul class="muted">
        <li>хранит сообщения и файлы для тех, кто сейчас не в сети, и отдаёт их, когда человек появится — даже если отправитель уже вышел;</li>
        <li>помогает соединиться устройствам из разных сетей (телефон в мобильном интернете ↔ ПК дома) без чужих серверов.</li>
      </ul>
      <p class="muted">Переписка остаётся зашифрованной: якорь не может её прочитать. Работает, пока ПК включён и Mycel запущен (можно свернуть в трей).</p>
      <p class="muted small">Mycel сам откроет порт на роутере (UPnP), если роутер это разрешает и у вас «белый» IP.</p>
      <Show when={url()}>
        <div class="anchor-status">
          <div>Адрес: <code>{url()}</code></div>
          <Show when={state()} fallback={<div class="muted">Проверяю доступность…</div>}>
            {(st) => (
              <>
                <div>Сервер якоря: {st()[2] ? "работает" : "не запущен, перезапускаю…"}</div>
                <div>Порт на роутере: {st()[1] ? "открыт автоматически" : "не открыт автоматически"}</div>
                <div>Доступ из интернета: {st()[0] ? "есть ✓" : "не подтверждён"}</div>
                <Show when={!st()[0]}>
                  <p class="muted small">
                    {st()[1]
                      ? "Порт открыт, но проверка изнутри сети не прошла. Часто это нормально: многие роутеры не умеют «заходить сами на себя». Проверьте с телефона через мобильный интернет. Если не работает — у провайдера, возможно, нет «белого» IP (CGNAT)."
                      : "Роутер не дал открыть порт. Включите UPnP в настройках роутера (обычно адрес 192.168.0.1 или 192.168.1.1, раздел «UPnP» или «NAT») либо пробросьте TCP-порт 3340 на этот ПК вручную."}
                  </p>
                </Show>
              </>
            )}
          </Show>
        </div>
      </Show>
      <div class="actions">
        <Show when={url()} fallback={<button disabled={busy()} onClick={() => apply(true)}>Сделать этот ПК якорем</button>}>
          <button disabled={busy()} onClick={() => apply(false)}>Выключить якорь</button>
          <button disabled={busy() || !state()} onClick={() => check().catch(() => {})}>Проверить ещё раз</button>
        </Show>
      </div>
      <Show when={msg()}>
        <p class="muted">{msg()}</p>
      </Show>
    </>
  );
}

// Server check (Settings): url → round trip in ms, or the reason it did not answer.
type Check = Record<string, { ms: number | null; err: string }>;
const checkServers = async (urls: string[], mailbox: boolean): Promise<Check> =>
  Object.fromEntries((await invoke<[string, number | null, string][]>("check_servers", { urls, mailbox })).map(([u, ms, err]) => [u, { ms, err }]));
function CheckMark(p: { c?: { ms: number | null; err: string } }) {
  return (
    <Show when={p.c}>
      {(c) => (c().ms !== null
        ? <span class="ok small">✓ {c().ms} мс</span>
        : <span class="error small" title={c().err}>✗ не отвечает</span>)}
    </Show>
  );
}

type NetInfo = { home: string | null; ours: string[]; fallback: boolean; n0: boolean; direct: number; relayed: number; public: string[]; error: [number, string] | null };
/** Settings → Связь: what the connection goes through right now and why it may fail, in plain words. */
function NetStatus(p: { space: Space }) {
  const [info, setInfo] = createSignal<NetInfo>();
  const load = () => invoke<NetInfo>("net_info").then(setInfo, () => setInfo(undefined));
  load();
  const timer = setInterval(load, 5000);
  onCleanup(() => clearInterval(timer));
  const kind = (u: string) =>
    u === anchor(p.space.id) ? "якорь пространства" : /n0\.iroh/.test(u) ? "публичный сервер n0" : info()?.ours.includes(u) ? "ваш сервер" : "сервер связи";
  return (
    <Show when={info()} fallback={<p class="muted">Проверяю сеть…</p>}>
      {(i) => (
        <div class="anchor-status">
          <h3>Сеть сейчас</h3>
          <div>Сервер связи: <Show when={i().home} fallback={<b>нет. Связь только напрямую (обычно это работает лишь в одной домашней сети)</b>}>
            {(h) => <><b>{kind(h())}</b> <code>{h()}</code></>}
          </Show></div>
          <Show when={i().fallback && i().ours.length}><div class="muted small">Ваши серверы не отвечают, временно используются публичные.</div></Show>
          <div>Публичные серверы n0: {i().n0 ? "включены" : "выключены"}</div>
          <div>Соединения с устройствами: <b>{i().direct}</b> напрямую, <b>{i().relayed}</b> через сервер связи</div>
          <p class="muted small">Напрямую — быстрее всего. «Через сервер» — тоже зашифровано, просто чуть медленнее: так бывает, когда роутер или провайдер не пускают прямое соединение.</p>
          <div>Ваш внешний адрес: <Show when={i().public.length} fallback={<span class="muted">не определён (провайдер прячет устройство за общим адресом; прямая связь из других сетей может не получаться)</span>}>
            <code>{i().public.join(", ")}</code>
          </Show></div>
          <div>Последняя ошибка подключения: <Show when={i().error} fallback={<span class="muted">нет</span>}>
            {(e) => <><span class="muted small">{new Date(e()[0]).toLocaleTimeString()}</span> <span class="error small">{e()[1]}</span></>}
          </Show></div>
        </div>
      )}
    </Show>
  );
}

function RelaySettings(p: { space: Space }) {
  const [checked, setChecked] = createSignal<Check>({});
  const [checking, setChecking] = createSignal(false);
  // The anchor is a relay too: check it with the backups.
  const targets = () => [...list(), ...(anchor(p.space.id) && !list().includes(anchor(p.space.id)!) ? [anchor(p.space.id)!] : [])];
  const check = async () => {
    setChecking(true);
    setChecked({});
    setChecked(await checkServers(targets(), false).catch(() => ({})));
    setChecking(false);
  };
  const [list, setList] = createSignal(relays(p.space.id));
  const [url, setUrl] = createSignal("");
  const [msg, setMsg] = createSignal("");
  const [now, setNow] = createSignal<string | null>();
  const refreshNow = () => invoke<string | null>("home_relay").then(setNow, () => setNow(null));
  refreshNow();
  const save = async (next: string[]) => {
    const prev = list();
    localStorage.setItem(sk("relays", p.space.id), JSON.stringify(next));
    setList(next);
    try {
      await reopen(p.space.id);
      setMsg("");
      setNow(undefined);
      refreshNow();
    } catch (e) {
      localStorage.setItem(sk("relays", p.space.id), JSON.stringify(prev));
      setList(prev);
      setMsg(errText(e));
    }
  };
  const add = (e: Event) => {
    e.preventDefault();
    let u = url().trim().replace(/\/+$/, "");
    if (!u) return;
    if (!/^https?:\/\//.test(u)) u = `https://${u}`;
    if (list().includes(u)) return setMsg("Такой сервер уже есть");
    setUrl("");
    save([...list(), u]);
  };
  const [packMsg, setPackMsg] = createSignal("");
  let packPicker!: HTMLInputElement;
  const exportPack = async () => {
    const to = android ? null : await saveFile({ defaultPath: "mycel.mycelpack", filters: [{ name: "mycelpack", extensions: ["mycelpack"] }] });
    if (!to && !android) return;
    invoke<string>("export_pack", { to }).then((path) => setPackMsg(`Сохранено: ${path}`), (e) => setPackMsg(errText(e)));
  };
  const importPack = async () => {
    const f = packPicker.files?.[0];
    packPicker.value = "";
    if (!f) return;
    try {
      const n = await invoke<number>("import_pack", new Uint8Array(await f.arrayBuffer()));
      setPackMsg(`Пакет принят (${n} шт.): новые сообщения появятся в чатах`);
    } catch (e) {
      setPackMsg(errText(e));
    }
  };
  return (
    <>
      <h3>Резервные серверы</h3>
      <p class="muted">Запасные серверы связи (iroh-relay) на случай, если основные недоступны: например, их блокирует провайдер. Mycel сам выбирает самый быстрый из доступных. Серверы видят только зашифрованный трафик, прочитать переписку не могут. Адреса из списка попадают в приглашения, так что новые участники тоже смогут ими пользоваться.</p>
      <div class="anchor-status">
        <div>Сейчас связь идёт через: <Show when={now() !== undefined} fallback={<span class="muted">проверяю…</span>}>
          <code>{now() ?? "только напрямую (сервер недоступен)"}</code>
        </Show></div>
      </div>
      <For each={list()} fallback={<p class="muted small">Список пуст.</p>}>
        {(r) => (
          <div class="relay-row">
            <code class="grow ellipsis">{r}</code>
            <CheckMark c={checked()[r]} />
            <button class="icon" title="Удалить" onClick={() => save(list().filter((x) => x !== r))}><Trash2 size={16} /></button>
          </div>
        )}
      </For>
      <form class="relay-row" onSubmit={add}>
        <input class="grow" placeholder="https://relay.example.com или http://1.2.3.4:3340" value={url()} onInput={(e) => setUrl(e.currentTarget.value)} />
        <button type="submit">Добавить</button>
      </form>
      <Show when={msg()}><p class="error">{msg()}</p></Show>
      <details class="muted">
        <summary>Где взять адрес сервера</summary>
        <ul>
          <Show when={!simple()}>
            <li><b>Якорь друга.</b> Если у кого-то из участников включён якорь, его адрес виден у него в «Настройки» → «Якорь» (вида <code>http://1.2.3.4:3340</code>). Попросите прислать и добавьте сюда.</li>
            <li><b>Ещё один свой ПК.</b> Установите на нём Mycel, войдите в пространство и нажмите «Настройки» → «Якорь» → «Сделать этот ПК якорем». Отдельная программа не нужна, адрес появится там же.</li>
            <li><b>VPS или сервер без экрана.</b> Нужна программа <code>mycel-anchor</code> (Linux или Windows): где её взять и как запустить — в разделе «Якорь» файла README проекта.</li>
          </Show>
          <li><b>Публичные iroh-relay.</b> Подойдёт любой сервер iroh-relay, например <code>https://euc1-1.staging-relay.n0.iroh.link</code>.</li>
        </ul>
        <p>Удалить сервер можно корзиной справа. Изменения применяются сразу, без перезапуска.</p>
      </details>
      <Show when={anchor(p.space.id) && !list().includes(anchor(p.space.id)!)}>
        <div class="relay-row">
          <span class="muted small">Якорь:</span>
          <code class="grow ellipsis">{anchor(p.space.id)}</code>
          <CheckMark c={checked()[anchor(p.space.id)!]} />
        </div>
      </Show>
      <div class="actions">
        <button class="primary" disabled={checking() || !targets().length} onClick={check}>{checking() ? "Проверяю…" : "Проверить серверы"}</button>
        <button onClick={() => save(DEFAULT_RELAYS)}>Вернуть список по умолчанию</button>
      </div>
      <h3>Без сети</h3>
      <p class="muted">Офлайн-пакет: сообщения этого {simple() ? "аккаунта" : "пространства"} одним файлом, зашифрованные как обычно. Передайте его флешкой или через другой мессенджер — получатель нажмёт «Импорт», и ему дойдёт то, что адресовано ему.</p>
      <div class="actions">
        <button onClick={exportPack}>Экспорт пакета</button>
        <button onClick={() => packPicker.click()}>Импорт пакета</button>
        <input ref={packPicker} type="file" hidden onChange={importPack} />
      </div>
      <Show when={packMsg()}><p class="muted">{packMsg()}</p></Show>
    </>
  );
}

function MailboxSettings(p: { space: Space }) {
  const [url, setUrl] = createSignal(mailbox() ?? "");
  const [ver, setVer] = createSignal("");
  getVersion().then(setVer, () => {});
  const [msg, setMsg] = createSignal("");
  const [checked, setChecked] = createSignal<Check>({});
  const [checking, setChecking] = createSignal(false);
  const check = async () => {
    setChecking(true);
    setChecked({});
    setChecked(await checkServers([mailbox()!], true).catch(() => ({})));
    setChecking(false);
  };
  const save = async (e: Event) => {
    e.preventDefault();
    let u = url().trim().replace(/\/+$/, "");
    if (u && !/^https?:\/\//.test(u)) u = `https://${u}`;
    const prev = localStorage.getItem("mailbox");
    localStorage.setItem("mailbox", u);
    setUrl(u);
    try {
      await reopen(p.space.id);
      setMsg(u ? "Сохранено. Сообщения для тех, кто не в сети, теперь ждут их в ящике." : "Ящик выключен.");
    } catch (err) {
      prev === null ? localStorage.removeItem("mailbox") : localStorage.setItem("mailbox", prev);
      setMsg(errText(err));
    }
  };
  return (
    <>
      <h3>Почтовый ящик</h3>
      <p class="muted">Хранит сообщения для тех, кто сейчас не в сети, до 30 дней. Получатель заберёт их, когда откроет Mycel, даже если вас самих уже нет онлайн. Ящик видит только зашифрованные данные. Адрес должен быть одинаковым у всех участников.</p>
      <form class="relay-row" onSubmit={save}>
        <input class="grow" placeholder="https://mycel-box.имя.workers.dev" value={url()} onInput={(e) => setUrl(e.currentTarget.value)} />
        <button type="submit">Сохранить</button>
      </form>
      <Show when={msg()}><p class="muted small">{msg()}</p></Show>
      <Show when={mailbox()}>
        <div class="actions">
          <button disabled={checking()} onClick={check}>{checking() ? "Проверяю…" : "Проверить ящик"}</button>
          <CheckMark c={checked()[mailbox()!]} />
        </div>
      </Show>
      <details class="muted">
        <summary>Как завести свой ящик (бесплатно, 5 минут)</summary>
        <p>Нужен бесплатный аккаунт Cloudflare. Пошаговая инструкция и код лежат в папке <code>mailbox</code> проекта (файл README). Коротко: создать базу D1, создать Worker, вставить код, привязать базу под именем <code>DB</code>, скопировать адрес вида <code>https://….workers.dev</code> сюда.</p>
        <p>Пустое поле выключает ящик: тогда сообщения доходят, только когда {simple() ? "отправитель" : "отправитель или якорь"} в сети.</p>
      </details>
      <p class="muted small">Mycel {ver()}</p>
      <p class="muted small">Эмодзи: Twemoji © Twitter и участники jdecked/twemoji, лицензия CC-BY 4.0</p>
      <p class="muted small">Стикеры: Fluent Emoji © Microsoft Corporation, лицензия MIT</p>
    </>
  );
}

// One's own sticker (stickers.tsx): a picture whose mime has `;sticker`.
const ownSticker = (m: { media: Media | null }) => !!m.media?.mime.endsWith(";sticker");
// Search ignores case and ё/е, like search_all in Rust.
const fold = (s: string) => s.toLowerCase().replace(/ё/g, "е");
// The capturing group makes split() keep the matches (odd items) for highlighting.
const findRe = (q: string) => new RegExp(`(${q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/[её]/gi, "[её]")})`, "iu");
// The found words in a one-line snippet: the text from a little before the first match.
const snippet = (text: string, q: string) => {
  const re = findRe(q), i = text.search(re);
  const t = i > 24 ? `…${text.slice(i - 16)}` : text;
  return t.split(re).map((x, k) => (k % 2 ? <mark>{x}</mark> : x));
};

// In-app update (update.rs): the newest release, when it is newer than this app.
type Release = { version: string; url: string };
const [release, setRelease] = createSignal<Release | null>(null);
const [progress, setProgress] = createSignal<number | null>(null); // % while the installer downloads
const checkUpdate = () => invoke<Release | null>("update_check");
// «Проверять обновления»: at start and once a day.
const [autoUpdate, setAutoUpdateSig] = createSignal(localStorage.getItem("update_auto") !== "0");
const setAutoUpdate = (on: boolean) => { localStorage.setItem("update_auto", on ? "1" : "0"); setAutoUpdateSig(on); };
const installUpdate = async (r: Release) => {
  setProgress(0);
  const off = await listen<{ done: number; total: number }>("update-progress", (e) =>
    setProgress(e.payload.total ? Math.round((e.payload.done * 100) / e.payload.total) : 0));
  try {
    await invoke("update_install", { url: r.url, version: r.version });
  } catch (e) {
    toast(errText(e));
  } finally {
    off();
    setProgress(null);
  }
};

const [notifySetup, setNotifySetup] = createSignal(false);
const closeNotifySetup = () => { localStorage.setItem("notify_setup", "1"); setNotifySetup(false); };

// Android first-run wizard: pushes need notifications, «Автозапуск» (vendor shells), battery «Без ограничений».
function NotifySetup() {
  const call = (action: string) => invoke<string>("android_notification_settings", { action });
  const [st, setSt] = createSignal<[boolean, boolean, boolean]>([false, false, false]); // notifications, battery, vendor shell
  const [auto, setAuto] = createSignal(localStorage.getItem("autostart_done") === "1");
  const [hint, setHint] = createSignal("");
  const refresh = () => call("status").then((s) => { const [n, b, v] = s.split(",").map((x) => x === "1"); setSt([n, b, v]); }, () => {});
  refresh();
  onMount(() => {
    const on = () => document.visibilityState === "visible" && refresh();
    document.addEventListener("visibilitychange", on);
    addEventListener("focus", on);
    onCleanup(() => { document.removeEventListener("visibilitychange", on); removeEventListener("focus", on); });
  });
  const run = (action: string) => call(action).then((t) => t && setHint(t), (e) => setHint(errText(e)));
  const step = (Icon: typeof Bell, title: string, text: string, done: boolean, button: string, action: () => void) => (
    <div class="setup-step" classList={{ done }}>
      <span class="setup-ic">{done ? <Check size={20} /> : <Icon size={20} />}</span>
      <div class="grow">
        <b>{title}</b>
        <p class="muted small">{text}</p>
        <button onClick={action}>{done ? "Открыть снова" : button}</button>
      </div>
    </div>
  );
  return (
    <div class="modal">
      <div class="card dialog setup">
        <h3>Чтобы уведомления приходили</h3>
        {step(Bell, "Уведомления", "Разрешите Mycel показывать уведомления.", st()[0], "Разрешить", () => run("system"))}
        <Show when={st()[2]}>
          {step(Smartphone, "Автозапуск", "Телефон не будит закрытый Mycel, пока автозапуск выключен. Включите его и нажмите «Готово».", auto(), "Открыть автозапуск", () => {
            run("autostart"); localStorage.setItem("autostart_done", "1"); setAuto(true);
          })}
        </Show>
        {step(Timer, "Батарея", "Выберите «Без ограничений» (на Xiaomi — «Контроль активности» → «Нет ограничений»).", st()[1], "Снять ограничения", () => run("battery"))}
        <div class="setup-step">
          <span class="setup-ic"><ShieldCheck size={20} /></span>
          <div class="grow">
            <b>Не смахивайте Mycel</b>
            <p class="muted small">Смахивание из недавних — это принудительная остановка: уведомления перестанут приходить. Просто сверните приложение.</p>
            <button onClick={() => run("test")}>Отправить тестовое уведомление</button>
          </div>
        </div>
        <Show when={hint()}><p class="muted small" role="status">{hint()}</p></Show>
        <button class="primary" onClick={closeNotifySetup}>Готово</button>
        <p class="muted small">Позже: Настройки → Уведомления → «Настроить уведомления».</p>
      </div>
    </div>
  );
}

function NotificationSettings() {
  const [notificationHint, setNotificationHint] = createSignal("");
  const [backgroundStatus, setBackgroundStatus] = createSignal("");
  const [continuousBackground, setContinuousBackground] = createSignal(false);
  if (android) invoke<string>("android_notification_settings", { action: "backgroundStatus" }).then(setBackgroundStatus, () => {});
  const backgroundMode = (enabled: boolean | null) =>
    invoke<boolean>("android_background_mode", { enabled }).then(setContinuousBackground, (e) => setNotificationHint(errText(e)));
  if (android) backgroundMode(null);
  const [vendorStatus, setVendorStatus] = createSignal("");
  if (android) invoke<string>("android_notification_settings", { action: "vendorStatus" }).then(setVendorStatus, () => {});
  const [androidSoundStatus, setAndroidSoundStatus] = createSignal("");
  if (android) onMount(() => {
    // Returning from system settings can fire both visibilitychange and
    // focus. Ignore a late response from before the notification change.
    let request = 0;
    const refresh = () => {
      const id = ++request;
      if (!document.hidden) void invoke<string>("android_notification_settings", { action: "soundStatus" })
        .then(status => { if (request === id) setAndroidSoundStatus(status); }, () => {});
    };
    refresh();
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    onCleanup(() => {
      request++;
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    });
  });
  const notificationSettings = async (action: "system" | "test" | "floating" | "wake" | "autostart" | "battery") => {
    try {
      setNotificationHint(await invoke<string>("android_notification_settings", { action }));
    } catch (e) {
      setNotificationHint(errText(e));
    }
  };
  return (
    <div class="settings-preferences">
      <Show when={windows}>
        <label class="check">
          <input type="checkbox" checked={incomingSound()} onChange={(e) => setIncomingSound(e.currentTarget.checked)} />
          Звук входящих сообщений
        </label>
        <p class="muted small">Пока Mycel в фокусе, входящие видны только в чате и счётчике. В фоне звучит сигнал Mycel, если Windows разрешает звук. Поверх полноэкранной игры плашки не появляются.</p>
      </Show>
      <label class="check">
        <input type="checkbox" checked={messageSound()} onChange={(e) => setMessageSound(e.currentTarget.checked)} />
        Звук отправки сообщений
      </label>
      <Show when={android}>
        <h3>Уведомления Android</h3>
        <button onClick={() => setNotifySetup(true)}>Настроить уведомления</button>
        <button onClick={() => notificationSettings("system")}>Звук и баннеры в настройках Android</button>
        <Show when={androidSoundStatus()}><p class="muted small" role="status">{androidSoundStatus()}</p></Show>
        <button onClick={() => notificationSettings("wake")}>Звук уведомлений закрытого Mycel</button>
        <p class="muted small">Смахните плашку в любую сторону или нажмите ×. Звук зависит от выбранного канала и режима «Не беспокоить».</p>
        <p class="muted">На Xiaomi: Настройки → Уведомления и строка состояния (или Центр управления) → Всплывающие уведомления → Mycel.</p>
        <Show when={backgroundStatus()}><p class="muted">{backgroundStatus()}</p></Show>
        <Show when={vendorStatus()}>
          <p class="muted">{vendorStatus()}</p>
          <button onClick={() => notificationSettings("autostart")}>Разрешить автозапуск</button>
          <button onClick={() => notificationSettings("battery")}>Батарея: без ограничений</button>
        </Show>
        <label class="check">
          <input type="checkbox" checked={continuousBackground()} onChange={(e) => backgroundMode(e.currentTarget.checked)} />
          Постоянная связь в фоне
        </label>
        <p class="muted">Поддерживает прямую связь, пока система держит службу запущенной. Повышает расход батареи и трафика.</p>
        <p class="muted">После принудительной остановки Mycel в настройках Android снова откройте приложение, чтобы получать уведомления.</p>
        <button onClick={() => notificationSettings("test")}>Проверить системное уведомление</button>
        <button onClick={() => notificationSettings("floating")}>Плашка Mycel поверх приложений (необязательно)</button>
        <Show when={notificationHint()}><p class="muted" role="status">{notificationHint()}</p></Show>
      </Show>
    </div>
  );
}

function AppSettings() {
  const [on, setOn] = createSignal(false);
  const [msg, setMsg] = createSignal("");
  invoke<boolean>("autostart", { on: null }).then(setOn, () => {});
  const [sttModel, setSttModel] = createSignal(0); // MB of downloaded models
  // "auto" = base (counted under "fast") + Vosk 73 MB.
  for (const [model, mb] of [["fast", 60], ["accurate", 190], ["auto", 73]] as const)
    invoke<boolean>("stt_model", { model }).then((y) => y && setSttModel((n) => n + mb), () => {});
  const check = () => {
    setMsg("Проверяю…");
    checkUpdate().then((r) => {
      setRelease(r);
      setMsg(r ? "" : "Установлена последняя версия");
    }, (e) => setMsg(errText(e)));
  };
  return (
    <>
      <label class="check">
        <input type="checkbox" checked={linkPreview()} onChange={(e) => (localStorage.setItem("link_preview", e.currentTarget.checked ? "1" : "0"))} />
        Предпросмотр ссылок
      </label>
      <p class="muted small">Страницу по ссылке загружаете только вы при отправке; получатель в сеть не ходит.</p>
      <h3>Расшифровка голосовых</h3>
      <label class="field">Когда расшифровывать
        <select value={sttMode()} onChange={(e) => setSttMode(e.currentTarget.value)}>
          <option value="button">По кнопке «В текст»</option>
          <option value="auto">Сразу, автоматически</option>
          <option value="off">Никогда (скрыть кнопку)</option>
        </select>
      </label>
      <label class="field">Как показывать текст
        <select value={sttView()} onChange={(e) => setSttView(e.currentTarget.value)}>
          <option value="full">Целиком</option>
          <option value="short">Две строки, нажать — раскрыть</option>
        </select>
      </label>
      <label class="field">Модель
        <select value={sttKind()} onChange={(e) => setSttKind(e.currentTarget.value)}>
          <option value="auto">Авто (RU: Vosk, EN: Whisper; 133 МБ)</option>
          <option value="fast">Только Whisper base (60 МБ, хуже на русском)</option>
          <option value="accurate">Только Whisper small (190 МБ, медленнее)</option>
        </select>
      </label>
      <p class="muted small">Автоматически — только когда модель уже скачана; голосовые расшифровываются по одному, на этом устройстве.</p>
      <Show when={sttModel()}>
        <button onClick={() => invoke("stt_delete").then(() => setSttModel(0), (e) => setMsg(errText(e)))}>Удалить модели расшифровки голосовых ({sttModel()} МБ)</button>
      </Show>
      <Show when={!android}>
        <label class="check">
          <input type="checkbox" checked={on()} onChange={(e) => invoke<boolean>("autostart", { on: e.currentTarget.checked }).then(setOn, (err) => toast(errText(err)))} />
          Запускать вместе с Windows
        </label>
        <p class="muted">Закрытие окна сворачивает Mycel в трей (значок у часов): сообщения и звонки продолжают приходить, уведомления показываются. Выйти полностью: правой кнопкой по значку → «Выйти». Когда Mycel полностью закрыт, новые сообщения придут при следующем запуске — {simple() ? "от отправителя или с сервера" : "от отправителя или от якоря"}.</p>
      </Show>
      <label class="check">
        <input type="checkbox" checked={autoUpdate()} onChange={(e) => setAutoUpdate(e.currentTarget.checked)} />
        Проверять обновления
      </label>
      <Show when={release()} fallback={<button onClick={check}>Проверить сейчас</button>}>
        {(r) => (
          <button class="primary" disabled={progress() !== null} onClick={() => installUpdate(r())}>
            {progress() === null ? `Обновить до ${r().version}` : `Загрузка… ${progress()}%`}
          </button>
        )}
      </Show>
      <Show when={msg()}><p class="muted">{msg()}</p></Show>
    </>
  );
}

function LoginSettings(p: { space: Space; refresh: () => void }) {
  const [old, setOld] = createSignal("");
  const [pw, setPw] = createSignal("");
  const [pw2, setPw2] = createSignal("");
  const [msg, setMsg] = createSignal("");
  const change = async (e: Event) => {
    e.preventDefault();
    if (!pw()) return setMsg("Введите новый пароль");
    if (pw() !== pw2()) return setMsg("Пароли не совпадают");
    try {
      await invoke("change_password", { old: old(), new: pw() });
      setOld("");
      setPw("");
      setPw2("");
      setMsg("Пароль изменён");
    } catch (e) {
      setMsg(errText(e));
    }
  };
  return (
    <>
      <h3>Вход</h3>
      <label class="check">
        <input type="checkbox" checked={!p.space.remembered}
          onChange={(e) => invoke("set_remember", { on: !e.currentTarget.checked }).then(p.refresh, (e) => setMsg(errText(e)))} />
        Запрашивать пароль при открытии аккаунта
      </label>
      <form class="section" onSubmit={change}>
        <input type="password" placeholder="Текущий пароль" value={old()} onInput={(e) => setOld(e.currentTarget.value)} />
        <input type="password" placeholder="Новый пароль" value={pw()} onInput={(e) => setPw(e.currentTarget.value)} />
        <input type="password" placeholder="Повторите новый пароль" value={pw2()} onInput={(e) => setPw2(e.currentTarget.value)} />
        <button>Сменить пароль</button>
        <Show when={msg()}><p class="muted small">{msg()}</p></Show>
      </form>
    </>
  );
}

// Settings → Резервная копия: a sealed `.mycelbak` of every space, restore, a chat as readable HTML.
function BackupSettings(p: { chats: string[] }) {
  const [pw, setPw] = createSignal("");
  const [pw2, setPw2] = createSignal("");
  const [media, setMedia] = createSignal(true);
  const [full, setFull] = createSignal(true);
  const [chat, setChat] = createSignal("");
  const [msg, setMsg] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [restoring, setRestoring] = createSignal(false);
  // Recovery phrase: kept by the OS vault, shown once when made; a backup sealed by it opens with the words.
  const [hasPhrase, setHasPhrase] = createSignal(false);
  const [byPhrase, setByPhrase] = createSignal(true);
  const [shown, setShown] = createSignal("");
  onMount(() => invoke<boolean>("has_phrase").then(setHasPhrase, () => {}));
  const newPhrase = async () => {
    if (hasPhrase() && !(await ask("Старые копии, сделанные по фразе, откроются только старой фразой. Создать новую?", { title: "Фраза восстановления", okLabel: "Создать", cancelLabel: "Отмена" }))) return;
    invoke<string>("new_phrase").then(setShown, (e) => setMsg(errText(e)));
  };
  const written = async () => {
    try {
      await invoke("set_phrase", { phrase: shown() });
      setHasPhrase(true);
      setByPhrase(true);
      setShown("");
    } catch (e) {
      setMsg(errText(e));
    }
  };
  const phrase = () => hasPhrase() && byPhrase();
  // Android: no save dialog paths, the file goes to Downloads.
  const target = async (name: string, ext: string) =>
    android ? null : save({ defaultPath: name, filters: [{ name: ext, extensions: [ext] }] });
  const make = async (e: Event) => {
    e.preventDefault();
    if (!phrase() && !pw()) return setMsg("Придумайте пароль для копии");
    if (!phrase() && pw() !== pw2()) return setMsg("Пароли не совпадают");
    const to = await target("mycel.mycelbak", "mycelbak");
    if (!to && !android) return;
    setBusy(true);
    setMsg("Создаём копию…");
    try {
      const [path, left] = await invoke<[string, string[]]>("backup", { to, password: pw(), media: media(), full: full(), phrase: phrase() });
      setPw("");
      setPw2("");
      setMsg(`Сохранено: ${path}` + (left.length ? `. Без пароля на этом устройстве не вошли: ${left.join(", ")}` : ""));
    } catch (e) {
      setMsg(errText(e));
    }
    setBusy(false);
  };
  const saveText = async () => {
    if (!(await ask("Сохранить текст открытого аккаунта на сервере? Копия шифруется 24 словами и заменит предыдущую для этой фразы.", { title: "Копия на сервере", okLabel: "Сохранить", cancelLabel: "Отмена" }))) return;
    setBusy(true);
    setMsg("Сохраняем текстовую копию…");
    try {
      await invoke("save_server_history", { server: server() });
      setMsg("Текстовая копия сохранена на сервере");
    } catch (e) {
      setMsg(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const enableAccountPhrase = async () => {
    setBusy(true);
    try {
      await invoke("enable_account_phrase", { server: server() });
      setMsg("Восстановление аккаунта по 24 словам включено");
    } catch (e) {
      setMsg(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const exportChat = async () => {
    if (!(await ask("В файле переписка будет НЕ зашифрована: её прочитает любой, у кого окажется файл. Продолжить?", { title: "Экспорт переписки", okLabel: "Экспортировать", cancelLabel: "Отмена" }))) return;
    const to = await target("chat.html", "html");
    if (!to && !android) return;
    invoke<string>("export_chat", { chat: chat(), to }).then((path) => setMsg(`Сохранено: ${path}`), (e) => setMsg(errText(e)));
  };
  return (
    <>
      <h3>Резервная копия</h3>
      <p class="muted">Один зашифрованный файл для нового телефона или после переустановки: история, контакты, настройки и, по выбору, вложения. С ключами переписка после восстановления продолжится; без них останется только история для чтения.</p>
      <form class="section" onSubmit={make}>
        <Show when={hasPhrase()}>
          <label class="check">
            <input type="checkbox" checked={byPhrase()} onChange={(e) => setByPhrase(e.currentTarget.checked)} />
            Зашифровать фразой восстановления (вместо пароля)
          </label>
        </Show>
        <Show when={!phrase()}>
          <input type="password" placeholder="Пароль копии" value={pw()} onInput={(e) => setPw(e.currentTarget.value)} />
          <input type="password" placeholder="Повторите пароль" value={pw2()} onInput={(e) => setPw2(e.currentTarget.value)} />
        </Show>
        <label class="check">
          <input type="checkbox" checked={media()} onChange={(e) => setMedia(e.currentTarget.checked)} />
          С фото, видео и файлами (скачанными на это устройство)
        </label>
        <label class="check">
          <input type="checkbox" checked={full()} onChange={(e) => setFull(e.currentTarget.checked)} />
          С ключами — продолжить переписку после восстановления
        </label>
        <Show when={full()}><p class="muted small">Восстанавливайте такую копию, только когда это устройство больше не используется (сменили телефон, переустановили). Чаты, где после копии менялся состав, могут не открыться — их контакты придётся добавить заново.</p></Show>
        <div class="actions">
          <button disabled={busy()}>Создать копию</button>
          <button type="button" onClick={() => setRestoring(true)}>Восстановить из копии</button>
        </div>
      </form>
      <div class="actions">
        <button disabled={busy() || !hasPhrase()} onClick={saveText}>Сохранить текст на сервере</button>
      </div>
      <Show when={!hasPhrase()}><p class="muted small">Для копии на сервере сначала создайте фразу восстановления.</p></Show>
      <h3>Фраза восстановления</h3>
      <p class="muted">24 слова открывают сохранённую копию. Чтобы они также возвращали доступ к аккаунту, включите восстановление на устройстве, где создали аккаунт.</p>
      <div class="actions">
        <button onClick={newPhrase}>{hasPhrase() ? "Создать новую фразу" : "Создать фразу восстановления"}</button>
        <button disabled={busy() || !hasPhrase()} onClick={enableAccountPhrase}>Включить восстановление аккаунта</button>
      </div>
      <Show when={shown()}>
        <div class="modal">
          <div class="card dialog">
            <h3>Фраза восстановления</h3>
            <p class="error">Запишите слова по порядку на бумаге. Больше они не покажутся. Кто знает фразу и получит файл копии, прочтёт всю переписку.</p>
            <ol style={{ columns: 2, margin: "8px 0", "padding-left": "28px" }}>
              <For each={shown().split(" ")}>{(w) => <li>{w}</li>}</For>
            </ol>
            <div class="actions">
              <button class="primary" onClick={written}>Я записал(а)</button>
              <button onClick={() => setShown("")}>Отмена</button>
            </div>
          </div>
        </div>
      </Show>
      <div class="actions">
        <select value={chat()} onChange={(e) => setChat(e.currentTarget.value)}>
          <For each={p.chats}>{(c) => <option value={c}>{c ? nameOf(c) : groupName()}</option>}</For>
        </select>
        <button onClick={exportChat}>Экспорт переписки</button>
      </div>
      <Show when={msg()}><p class="muted small">{msg()}</p></Show>
      <Show when={restoring()}><Restore onClose={() => setRestoring(false)} /></Show>
    </>
  );
}

// Restore from a `.mycelbak`: new spaces with the backup's password, then the app starts over in them.
function Restore(p: { onClose: () => void }) {
  const [path, setPath] = createSignal("");
  const [pw, setPw] = createSignal("");
  const [err, setErr] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [fromServer, setFromServer] = createSignal(false);
  const [archiveServer, setArchiveServer] = createSignal(server().split(/\s+/)[0]);
  // By recovery phrase: 24 fields with the BIP-39 list as autocomplete; the checksum is checked by Rust.
  const [byPhrase, setByPhrase] = createSignal(false);
  const [words, setWords] = createSignal<string[]>(Array(24).fill(""));
  const [list, setList] = createSignal<Set<string>>(new Set());
  const usePhrase = (on: boolean) => {
    setByPhrase(on);
    if (on && !list().size) invoke<string[]>("phrase_words").then((l) => setList(new Set(l)), () => {});
  };
  // A pasted phrase fills the fields from this one on.
  const setWord = (i: number, v: string) => {
    const parts = v.toLowerCase().trim().split(/\s+/);
    const w = [...words()];
    if (parts.length > 1) parts.slice(0, 24 - i).forEach((p, k) => (w[i + k] = p));
    else w[i] = v.toLowerCase().trim();
    setWords(w);
  };
  // The list gives hints; Rust validates the words and checksum.
  const bad = (w: string) => !!w && list().size > 0 && ![...list()].some((x) => x.startsWith(w));
  const phraseFilled = () => words().every(Boolean);
  // Android pickers give content:// URIs: the file is read here and stashed (as for attachments).
  let picker!: HTMLInputElement;
  const pick = async () => {
    setErr("");
    try {
      if (android) picker.click();
      else {
        const file = await open({ filters: [{ name: "Mycel", extensions: ["mycelbak"] }] });
        if (typeof file === "string") setPath(file);
      }
    } catch (e) {
      setErr(errText(e));
    }
  };
  const stash = async () => {
    const f = picker.files?.[0];
    if (!f) return;
    setPath("");
    setBusy(true);
    try {
      setPath(await invoke<string>("stash", new Uint8Array(await f.arrayBuffer()), { headers: { name: encodeURIComponent(f.name) } }));
    } catch (e) {
      setErr(`Не удалось прочитать файл: ${errText(e)}`);
    } finally {
      picker.value = "";
      setBusy(false);
    }
  };
  const run = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    setErr("");
    try {
      if (fromServer()) {
        await invoke("restore_server_history", { server: archiveServer().trim(), phrase: words().join(" ") });
      } else {
        await invoke("restore_backup", { path: path(), password: byPhrase() ? words().join(" ") : pw(), phrase: byPhrase() });
      }
      await invoke("close_space");
      location.reload();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <div class="modal" onClick={(e) => !busy() && e.target === e.currentTarget && p.onClose()}>
      <form class="card dialog" onSubmit={run}>
        <h3>Восстановить переписку из копии</h3>
        <label class="check">
          <input type="checkbox" disabled={busy()} checked={fromServer()} onChange={(e) => {
            setFromServer(e.currentTarget.checked);
            setErr("");
            usePhrase(e.currentTarget.checked);
          }} />
          Восстановить текст с сервера
        </label>
        <Show when={fromServer()} fallback={<>
          <input ref={picker} type="file" hidden onChange={stash} />
          <button type="button" disabled={busy()} onClick={pick}>{path() ? baseName(path()) : "Выбрать файл .mycelbak"}</button>
          <label class="check">
            <input type="checkbox" checked={byPhrase()} onChange={(e) => usePhrase(e.currentTarget.checked)} />
            По фразе из 24 слов
          </label>
          <p class="muted small">Копия с ключами вернёт этот же аккаунт: на старом устройстве его потом не открывайте.</p>
        </>}>
          <input aria-label="Сервер копии" value={archiveServer()} onInput={(e) => setArchiveServer(e.currentTarget.value)} />
        </Show>
        <Show when={byPhrase()} fallback={<input type="password" placeholder="Пароль копии" value={pw()} onInput={(e) => setPw(e.currentTarget.value)} />}>
          <datalist id="bip39">
            <For each={[...list()]}>{(w) => <option value={w} />}</For>
          </datalist>
          <div style={{ display: "grid", "grid-template-columns": "1fr 1fr 1fr", gap: "4px" }}>
            <Index each={words()}>
              {(w, i) => (
                <input list="bip39" autocapitalize="off" autocomplete="off" spellcheck={false} placeholder={`${i + 1}`} value={w()}
                  style={{ "min-width": 0, "border-color": bad(w()) ? "var(--danger)" : undefined }}
                  onPaste={(e) => {
                    const value = e.clipboardData?.getData("text").trim();
                    if (value && /\s/.test(value)) {
                      e.preventDefault();
                      setWord(i, value);
                    }
                  }}
                  onInput={(e) => setWord(i, e.currentTarget.value)} />
              )}
            </Index>
          </div>
        </Show>
        <p class="muted small">{fromServer()
          ? "Введите 24 слова, которыми зашифровали копию. Текст откроется как история для чтения."
          : "Выберите пароль или 24 слова, которыми зашифровали файл. Для входа в аккаунт нужен QR или ссылка с основного устройства."}</p>
        <Show when={err()}><p class="error">{err()}</p></Show>
        <div class="actions">
          <button class="primary" disabled={busy() || (fromServer() ? !archiveServer().trim() || !phraseFilled() : !path() || (byPhrase() ? !phraseFilled() : !pw()))}>{busy() ? "Подождите…" : "Восстановить"}</button>
          <button type="button" disabled={busy()} onClick={p.onClose}>Отмена</button>
        </div>
      </form>
    </div>
  );
}

// Android camera scan of one QR code; throws "cancelled" on back.
async function scanQr(): Promise<string> {
  const bs = await import("@tauri-apps/plugin-barcode-scanner");
  // The plugin's scan() fails unless the camera permission was asked for first.
  if ((await bs.checkPermissions()) !== "granted" && (await bs.requestPermissions()) !== "granted")
    throw "Нет доступа к камере: разрешите его Mycel в настройках телефона";
  // Android back cancels the scan (otherwise it closes the app): give it a history entry to pop.
  history.pushState(null, "");
  let back = false;
  const onBack = () => ((back = true), bs.cancel());
  addEventListener("popstate", onBack, { once: true });
  localStorage.setItem("scanning", "1");
  try {
    return (await bs.scan({ formats: [bs.Format.QRCode] })).content;
  } finally {
    localStorage.removeItem("scanning");
    removeEventListener("popstate", onBack);
    if (!back) history.back();
  }
}

function Onboard(p: { how?: How; setHow: (h: How) => void; link: string; setLink: (v: string) => void; onDone: () => Promise<void>; prepareAccount: (password: string) => Promise<string>; discardDraft: () => Promise<void>; onCancel?: () => void; canceling: boolean }) {
  const [name, setName] = createSignal("");
  // Set while the camera scanner is open: if it is still set on the next start, the scanner crashed the app.
  const crashed = localStorage.getItem("scanning") === "1";
  localStorage.removeItem("scanning");
  const [err, setErr] = createSignal(crashed ? "Сканер QR не сработал на этом телефоне. Скопируйте ссылку-приглашение и вставьте её в поле выше" : "");
  const [busy, setBusy] = createSignal("");
  const [stage, setStage] = createSignal("");
  const run = async (what: string, cmd: string, args?: Record<string, unknown>) => {
    if (busy() || p.canceling) return;
    setBusy(what);
    setErr("");
    // Joining is one call: the hint just follows the clock (the core gives up after 40 s).
    setStage("Ищу пригласившего…");
    const slow = setTimeout(() => setStage("Всё ещё ищу… Mycel у пригласившего должен быть открыт и в сети"), 12000);
    try {
      await invoke(cmd, args);
      if (what === "join") localStorage.setItem("joined", p.link.trim()), p.setLink("");
      // Main asks again if this fails.
      await invoke("set_profile", { space: spaceId, name: name().trim(), avatar: "", color: Math.floor(Math.random() * PALETTE.length) }).catch(() => {});
      await p.onDone();
    } catch (e) {
      setErr(errText(e));
    }
    clearTimeout(slow);
    setBusy("");
  };
  return (
    <Show when={p.how && p.how !== "password"} fallback={
      <div class="center">
        <QuickStart prepare={p.prepareAccount} discard={p.discardDraft} startByPassword={p.how === "password"} color={Math.floor(Math.random() * PALETTE.length)} onDone={p.onDone} scan={android ? scanQr : undefined} onCancel={p.onCancel} canceling={p.canceling} />
      </div>
    }>
    <div class="center">
      <div class="card intro">
        <img src={logo} class="logo" alt="" />
        <h1>{p.how === "join" ? (simple() ? "Принять приглашение" : "Вступить по ссылке") : p.how === "create" && !simple() ? "Новое пространство" : "Добро пожаловать"}</h1>
        <p class="muted">
          {simple() ? (p.how === "join" ? "Представьтесь и вставьте ссылку, которую вам прислали" : "Начните сами и добавляйте контакты своей ссылкой — или вставьте ссылку, которую вам прислали")
            : p.how === "join" ? "Представьтесь и вставьте ссылку-приглашение" : p.how === "create" ? "Остался один шаг" : "Создайте своё пространство или вступите в существующее по ссылке-приглашению"}
        </p>
        <input placeholder="Как вас зовут?" maxLength={64} value={name()} onInput={(e) => setName(e.currentTarget.value)} autofocus />
        <Show when={!name().trim()}><p class="muted small">Имя увидят другие участники</p></Show>
        <Show when={p.how !== "join"}>
          <button class="primary" disabled={!!busy() || !name().trim()} onClick={() => run("create", "create_space")}>
            <Plus size={18} /> {busy() === "create" ? "Создаём…" : simple() ? "Начать" : "Создать пространство"}
          </button>
        </Show>
        <Show when={!p.how}><div class="or"><span>или</span></div></Show>
        <Show when={p.how !== "create"}>
          <textarea rows={3} placeholder="mycel://join/…" value={p.link} onInput={(e) => p.setLink(e.currentTarget.value)} />
          <Show when={android}>
            <button disabled={!!busy()} onClick={async () => {
              try {
                p.setLink(await scanQr());
              } catch (e) {
                if (errText(e) !== "cancelled") setErr(errText(e));
              }
            }}><Camera size={18} /> Сканировать QR</button>
          </Show>
          <button classList={{ primary: p.how === "join" }} disabled={!!busy() || !p.link.trim() || !name().trim()} onClick={() => run("join", "join", { link: p.link })}>
            <Link size={18} /> {busy() === "join" ? (simple() ? "Подключаемся…" : "Вступаем…") : simple() ? "Принять приглашение" : "Вступить по ссылке"}
          </button>
          <Show when={busy() === "join"}><p class="muted small">{stage()}</p></Show>
        </Show>
        <Show when={err()}><p class="error">{err()}</p></Show>
        <Show when={p.onCancel}>
          <button type="button" disabled={!!busy() || p.canceling} onClick={() => p.onCancel?.()}><ArrowLeft size={18} /> Отмена</button>
        </Show>
        <Show when={p.how}>
          <button type="button" class="link" disabled={!!busy()} onClick={() => (setErr(""), p.setHow(p.how === "join" ? "create" : "join"))}>
            {p.how === "join" ? (simple() ? "Начать самому" : "Лучше создать своё пространство") : "Есть ссылка-приглашение?"}
          </button>
        </Show>
      </div>
    </div>
    </Show>
  );
}

const [active, setActive] = createSignal<Active>();
const [tiles, setTiles] = createSignal<Peer[]>([]);
let media: CallMedia | undefined;
let callStarting = false;
let callEnding = false;

function Main(p: { dir: string; theme: string; setTheme: (t: string) => void; accent: string; setAccent: (t: string) => void; space: Space; spaces: Space[]; onLeave: () => void; onRecover: () => Promise<void>; refresh: () => void; onEnter: (id: string) => void; onAdd: () => void; pendingAnswer?: CallSignal; onAnswerHandled: () => void; pendingNotification?: MessageNotification; onNotificationHandled: () => void }) {
  // Theme and accent are local-first and sync only to devices of this profile.
  const lookSpace = p.space.id;
  const lookCache = `look:${lookSpace}`;
  const applyLook = (v: Look) => batch(() => { p.setTheme(v.theme); p.setAccent(v.accent); });
  const lookSync = appearanceSync({
    apply: applyLook,
    saveCache: (v, pending) => saveLocal(lookCache, (pending ? "!" : "") + lookValue(v)),
    write: (v) => archiveOnly() ? Promise.resolve() : invoke("set_look", { space: lookSpace, v: lookValue(v) }),
    read: () => archiveOnly() ? Promise.resolve(null) : invoke<string | null>("get_look", { space: lookSpace }),
  });
  const look = (theme: string, accent: string) => {
    const value = parseLook(`${theme} ${accent}`);
    if (value && (theme !== p.theme || accent !== p.accent)) lookSync.select(value);
  };
  onMount(() => {
    const cached = readLocal(lookCache);
    const value = parseLook(cached?.replace(/^!/, "") ?? null);
    if (value && cached?.startsWith("!")) lookSync.select(value);
    else {
      applyLook(value ?? defaultLook);
      void lookSync.pull();
    }
    const focus = () => void lookSync.pull();
    addEventListener("focus", focus);
    onCleanup(() => {
      lookSync.dispose();
      removeEventListener("focus", focus);
    });
  });
  const [del, setDel] = createSignal(false);
  const [deleteAccount, setDeleteAccount] = createSignal<Space>();
  const archiveOnly = () => !!p.space.archiveOnly;
  const [tab, setTab] = createSignal<Tab>("chats");
  const [chatOpen, setChatOpen] = createSignal(false);
  const [find, setFind] = createSignal<string>(); // chat list search, undefined = closed
  const [arch, setArch] = createSignal(false); // the chats tab shows the archive
  const openArch = () => (history.pushState(null, ""), setArch(true));
  const [sub, setSub] = createSignal("");
  const [settings, setSettings] = createSignal(false);
  let settingsFrom: HTMLElement | undefined;
  const openSettings = (page = "") => {
    if (!settings()) {
      const from = document.activeElement;
      settingsFrom = from instanceof HTMLElement && !from.closest(".navigation-sheet") ? from : menuTrigger;
    }
    setSub(page);
    setSettings(true);
  };
  const closeSettings = () => {
    setSettings(false);
    setSub("");
    requestAnimationFrame(() => {
      const focus = settingsFrom?.isConnected && settingsFrom !== document.body ? settingsFrom : menuTrigger;
      focus?.focus({ preventScroll: true });
    });
  };
  if (android && localStorage.getItem("notify_setup") !== "1") setNotifySetup(true);
  const openSub = (page: string) => setSub(page);
  // The open chat: "" = the space chat, else the 1:1 partner's id.
  const [chat, setChat] = createSignal("");
  const [msgs, setMsgs] = createSignal<Msg[]>([]);
  const members = people;
  const [peers, setPeers] = createSignal(0);
  const [rows, setRows] = createSignal<ChatRow[]>([]);
  const [callList, setCallList] = createSignal<CallView[]>([]);
  const [focused, setFocused] = createSignal(document.hasFocus());
  const [visible, setVisible] = createSignal(!document.hidden);
  const wideQuery = matchMedia("(min-width: 900px)");
  const [wide, setWide] = createSignal(wideQuery.matches);
  const chatVisible = () => (wide() || chatOpen()) && focused() && visible() && !settings();
  createRenderEffect(() => setOpenName(p.space.name));
  const sessionSpace = p.space.id;
  let disposed = false, membersRead = 0, chatRead = 0;
  const isCurrent = () => !disposed && spaceId === sessionSpace;
  onCleanup(() => {
    disposed = true;
    clearTimeout(rowTimer);
    if (spaceId === sessionSpace) clearTyping();
  });
  // The personal space has no common chat ("").
  const [loaded, setLoaded] = createSignal(false); // the chat list came at least once: no skeleton after that
  const loadChats = async () => {
    if (!isCurrent()) return;
    const ticket = ++chatRead;
    const data = await invoke<ChatRow[]>("chats");
    if (!isCurrent() || ticket !== chatRead) return;
    setRows(personal() ? data.filter((x) => x.id) : data);
    setLoaded(true);
  };
  // The anchor runs in spaces mode only: switching the mode applies that at once.
  createEffect(on(simple, () => reopen(p.space.id).then(loadChats, (e) => toast(errText(e))), { defer: true }));
  // Unread counts follow our Read receipts: reload them once the receipt is stored.
  const markRead = () => {
    if (!document.hidden && document.hasFocus() && !archiveOnly() && !rows().find((r) => r.id === chat())?.readOnly) {
      return invoke("mark_read", { chat: chat(), automatic: true }).catch(() => {}).then(loadChats);
    }
  };
  const toggleMute = (on: boolean) =>
    invoke("set_muted", { chat: chat(), on }).then(loadChats, (e) => setCallErr("Не удалось изменить уведомления: " + errText(e)));
  createEffect(() => chatVisible() && msgs() && untrack(markRead));
  // Only the chat visible in the focused window stays quiet.
  createEffect(() => {
    const open = chatVisible() && !archiveOnly();
    if (android && open) dismissAlerts(p.space.id, chat());
    void invoke("set_open_chat", { space: sessionSpace, chat: open ? `${sessionSpace}/${chat()}` : "" }).catch(() => {});
  });
  onCleanup(() => { void invoke("set_open_chat", { space: sessionSpace, chat: "" }).catch(() => {}); });
  const sum = (rs: ChatRow[]) => rs.reduce((n, r) => n + r.unread, 0);
  const archived = () => rows().filter((r) => r.archived);
  const unread = () => sum(rows().filter((r) => !r.archived));
  const setFlag = (cmd: "set_muted" | "set_pinned" | "set_archived", id: string, on: boolean) =>
    invoke(cmd, { chat: id, on }).then(loadChats, (e) => toast("Не удалось изменить чат: " + errText(e)));
  // Chat row gestures, like on messages: right click or holding opens the menu, sliding left archives.
  const [rowMenu, setRowMenu] = createSignal<{ id: string; x: number; y: number }>();
  const [rowShown, rowLeaving] = lingering(rowMenu);
  const [rowSwipe, setRowSwipe] = createSignal<{ id: string; dx: number }>();
  let rowTimer = 0, rowHeld = false, rowTouch: { x: number; y: number } | undefined;
  const rowPress = (e: PointerEvent, id: string) => {
    rowHeld = false;
    if (e.pointerType !== "touch") return;
    const { clientX: x, clientY: y } = e;
    rowTouch = { x, y };
    rowTimer = window.setTimeout(() => ((rowHeld = true), (rowTouch = undefined), setRowMenu({ id, x, y })), 500);
  };
  const rowMove = (e: PointerEvent, id: string) => {
    if (!rowTouch) return;
    const dx = e.clientX - rowTouch.x;
    if (!rowSwipe() && Math.hypot(dx, e.clientY - rowTouch.y) < 10) return;
    clearTimeout(rowTimer);
    rowHeld = true; // not a tap any more
    setRowSwipe({ id, dx: Math.min(0, Math.max(dx, -100)) });
  };
  // A right click, or the WebView's own long press arriving before our timer.
  const rowContext = (e: MouseEvent, id: string) => {
    e.preventDefault();
    clearTimeout(rowTimer);
    rowHeld ||= !!rowTouch;
    rowTouch = undefined;
    setRowMenu({ id, x: e.clientX, y: e.clientY });
  };
  // pointercancel means the list took the gesture to scroll.
  const rowRelease = (e: PointerEvent, r: ChatRow) => {
    clearTimeout(rowTimer);
    if (e.type === "pointerup" && (rowSwipe()?.dx ?? 0) <= -70) setFlag("set_archived", r.id, !r.archived);
    rowTouch = undefined;
    setRowSwipe(undefined);
  };

  const loadMembers = async () => {
    if (!isCurrent() || archiveOnly()) return;
    const ticket = ++membersRead;
    const result = await invoke<Member[]>("members");
    if (!isCurrent() || ticket !== membersRead) return;
    setPeople((before) => before.length === result.length && result.every((m, i) => {
      const old = before[i];
      return Object.keys(m).every((k) => m[k as keyof Member] === old[k as keyof Member]);
    }) ? before : result);
  };
  const loadCalls = async () => {
    if (!isCurrent()) return;
    const result = await invoke<CallView[]>("calls_list");
    if (isCurrent()) setCallList(result);
  };
  // Latest call wins; unchanged messages keep their objects, so their bubbles (and media) don't re-render.
  let seq = 0;
  const reload = async () => {
    if (!isCurrent()) return;
    const s = ++seq;
    const c = chat();
    const fresh = await invoke<Msg[]>("history", { chat: c });
    if (!isCurrent() || s !== seq || c !== chat()) return;
    const old = new Map(msgs().map((m) => [m.id, m]));
    setMsgs(fresh.map((m) => {
      const o = old.get(m.id);
      // A delivery tick or a playback mark must not tear down a playing audio element.
      if (o?.media?.kind === "voice" && m.media?.kind === "voice") {
        o.status = m.status;
        o.voicePlayed = m.voicePlayed;
      }
      if (o && JSON.stringify(o) === JSON.stringify(m)) return o;
      return m.media?.kind === "voice" ? createMutable(m) : m;
    }));
    loadChats();
  };
  const [profile, setProfile] = createSignal<string>();
  // «Удалить чат» stays on this device; «Удалить контакт» also hides the person in «Контакты» (no kick in the protocol).
  const deleteChat = async (id: string, contact: boolean) => {
    const text = contact
      ? `Удалить ${nameOf(id)} из контактов? Переписка удалится с этого устройства${simple() ? "" : ", из пространства человек не исключается"}`
      : `Удалить чат с ${nameOf(id)}? Переписка удалится только на этом устройстве`;
    if (!(await ask(text, { title: contact ? "Удалить контакт" : "Удалить чат", kind: "warning", okLabel: "Удалить", cancelLabel: "Отмена" }))) return;
    try {
      await invoke("delete_chat", { space: sessionSpace, chat: id, contact });
    } catch (e) {
      return message("Не удалось удалить: " + errText(e), { kind: "error" });
    }
    setProfile();
    if (chat() === id) {
      setMsgs([]);
      setChat("");
      if (chatOpen()) history.back();
    }
    loadChats();
    loadMembers();
  };
  const openChat = async (id: string) => {
    if (id && memberOf(id)?.me) return;
    setCallErr("");
    try {
      if (id && !archiveOnly() && !rows().find((r) => r.id === id)?.readOnly) await invoke("open_dm", { peer: id });
      setTab("chats");
      if (chat() !== id) {
        setMsgs([]);
        setChat(id);
        await reload();
      }
    } catch (e) {
      return message("Не удалось открыть чат: " + errText(e), { kind: "error" });
    }
    if (!chatOpen()) history.pushState(null, "");
    setChatOpen(true);
  };
  const [notificationTarget, setNotificationTarget] = createSignal<MessageNotification>();
  createEffect(on(() => p.pendingNotification, async (target) => {
    if (!target || target.space !== p.space.id) return;
    if (!target.chat && personal()) return p.onNotificationHandled();
    await openChat(target.chat);
    if (p.pendingNotification !== target) return;
    p.onNotificationHandled();
    if (chat() === target.chat && chatOpen()) {
      setNotificationTarget(target);
      if (!msgs().some((m) => m.id === target.message)) await reload().catch(() => {});
    }
  }));

  // Calls (§9): `incoming` rings full screen; `active` (module level: a call outlives a space
  // switch, its node stays open in the background) is the call screen (started = 0 while ringing out).
  const [callErr, setCallErr] = createSignal("");
  const [callWaiting, setCallWaiting] = createSignal<number>();
  const clearCall = () => {
    media?.stop();
    media = undefined;
    setTiles([]);
    setActive(undefined);
    setCallWaiting(undefined);
  };
  const endCall = async () => {
    if (callEnding) return;
    callEnding = true;
    clearCall();
    await invoke("call_end").catch(() => {});
    callEnding = false;
    reload();
  };
  // The call goes on in another space: the app keeps this space's node open until it ends.
  const afterCall = (go: () => void) => go();
  const enterSpace = (id: string) => afterCall(() => {
    const r = rows().find((x) => !x.id);
    if (r?.last) lastMsg.set(p.space.id, { text: preview(r), ts: r.last.ts });
    p.onEnter(id);
  });
  const accountRows = () => p.spaces.filter((s) => s.name === SIMPLE_NAME && !s.archiveOnly);
  const accountId = () => p.space.name === SIMPLE_NAME ? p.space.id : p.space.profileOwner;
  const myName = () => members().find((m) => m.me)?.name;
  createEffect(() => {
    const name = myName();
    if (!name || p.space.name !== SIMPLE_NAME || archiveOnly()) return;
    try { localStorage.setItem(`acct_name:${p.space.id}`, name); } catch {}
  });
  const accountAction = (action: () => void) => {
    if (active() || callStarting || callEnding) {
      toast("Сначала завершите звонок, чтобы сменить аккаунт");
      return;
    }
    action();
  };
  const switchAccount = (id: string) => {
    if (!accountRows().some((a) => a.id === id) || id === p.space.id) return;
    accountAction(() => p.onEnter(id));
  };
  const addAccount = () => accountAction(p.onAdd);
  type SettingRow = [string, typeof Mic, string];
  const settingsGroups = () => {
    const make = (title: string, rows: SettingRow[]) => ({ title, rows });
    return [
      make("Основное", [
        ["Оформление", Palette, "Тема, обои, текст и анимации"],
        ["Уведомления", Bell, android ? "Звук, баннеры и фоновая связь" : "Звуки сообщений"],
      ]),
      make("Безопасность", [
        ...(!archiveOnly() ? [["Аккаунты", Users, "Переключение и управление аккаунтами"] as SettingRow] : []),
        ...(!archiveOnly() ? [
          ["Конфиденциальность", EyeOff, "Время захода, звонки, прочтение, поиск"],
          ["Устройства", Smartphone, "Телефон и ПК как один аккаунт"],
        ] as SettingRow[] : []),
        ["Вход", LockIcon, "Пароль и автоматический вход"],
      ]),
      ...(!archiveOnly() ? [make("Подключение", [
        ["Голос и видео", Mic, "Микрофон, камера, громкость"],
        ["Связь", Wifi, "Серверы и почтовый ящик" + (android || simple() ? "" : ", якорь")],
      ])] : []),
      make("Данные и приложение", [
        ["Приложение", Monitor, "Обновления, ссылки и расшифровка голосовых"],
        ["Резервная копия", Archive, "Копия, восстановление, экспорт чата"],
        [simple() ? "Данные" : "Пространство", Database, "Хранение и удаление"],
        ...(!archiveOnly() ? [["Другие способы", Layers, "Режим пространств и свой сервер"] as SettingRow] : []),
      ]),
    ];
  };
  const spaceLast = (id: string) => {
    const l = lastMsg.get(id);
    return l && { text: l.text, time: when(l.ts) };
  };
  const openMedia = async (video: boolean) => {
    media = new CallMedia(setTiles);
    await media.start(video, p.space.id);
  };
  const startCall = async (video: boolean, to = chat()) => {
    if (active() || callStarting || callEnding) return;
    callStarting = true;
    setCallErr("");
    try {
      if (to) await invoke("open_dm", { peer: to });
      await openMedia(video);
      setActive({ id: await invoke<string>("call_start", { chat: to, video }), space: p.space.id, video, started: 0, peers: [], chat: to });
      setCallWaiting(CALL_WAIT_MS);
      reload();
      loadCalls();
    } catch (e) {
      setCallErr("Не удалось начать звонок: " + errText(e));
      await endCall();
    } finally {
      callStarting = false;
    }
  };
  // Answers the ring, or joins a call still going on from its line in the chat.
  const acceptCall = async (c: Pick<CallSignal, "id" | "video" | "chat">, incomingCall = false) => {
    if (callStarting || callEnding) return;
    callStarting = true;
    setCallErr("");
    try {
      if (active()) await endCall();
      await openMedia(c.video);
      const peers = await invoke<string[]>("call_accept", { id: c.id, space: p.space.id });
      setActive({ id: c.id, space: p.space.id, video: c.video, started: Date.now(), peers, chat: c.chat });
      setCallWaiting(undefined);
    } catch (e) {
      setCallErr("Не удалось ответить: " + errText(e));
      clearCall();
      if (incomingCall) void message(errText(e), { title: "Не удалось ответить", kind: "error" });
    } finally {
      callStarting = false;
    }
  };
  createEffect(() => {
    const c = p.pendingAnswer;
    if (c?.space !== p.space.id) return;
    p.onAnswerHandled();
    if (Date.now() - c.ts < CALL_WAIT_MS) void acceptCall(c, true);
    else void message("Входящий звонок уже завершён.", { title: "Звонок" });
  });
  const onCall = (c: CallSignal) => {
    const a = active();
    if (a?.id === c.id && a.space === c.space && !c.own) {
      if (c.action === "accept") setActive({ ...a, started: a.started || Date.now(), peers: [...new Set([...a.peers, c.author])] });
      if (c.action === "end" || c.action === "reject") {
        const peers = a.peers.filter((p) => p !== c.author);
        setActive({ ...a, peers, rejectedInvite: c.action === "reject" ? c : undefined });
        media?.drop(c.device);
        // Keep the call lobby alive after a participant leaves. The caller or a group member can
        // join again from the active call line for up to three minutes.
      }
    }
    if (c.space !== p.space.id) return;
    if (c.chat === chat()) reload();
    else loadChats();
    loadCalls();
  };
  // A call is a lobby until its three-minute lifetime expires. The last participant leaving does
  // not end it, so another person can join from the active call line.
  const pollPeers = () => isCurrent() && invoke<number>("peers").then((n) => { if (isCurrent()) setPeers(n); }, () => {});
  let callSessionPoll = 0;
  const pollCallSession = () => {
    const before = active()?.id;
    if (!before) return;
    const currentMedia = media;
    invoke<CallSession | null>("call_session").then((session) => {
      if (active()?.id !== before || media !== currentMedia) return;
      if (!session) {
        void endCall();
        return;
      }
      if (before !== session.id) return;
      setCallWaiting(session.waiting_ms ?? undefined);
    }).catch(() => {});
  };
  onMount(() => {
    const tasks: (() => void)[] = [];
    const watch = <T,>(name: string, f: (payload: T) => void) =>
      listen<T>(name, (e) => { if (isCurrent()) f(e.payload); }).then((unlisten) => {
        if (disposed) unlisten();
        else tasks.push(unlisten);
      }, () => {});
    const safe = (job: Promise<unknown>) => void job.catch(() => {});
    const onMsg = ([source, c]: [string, string]) => {
      if (source === sessionSpace) safe(c === chat() ? reload() : loadChats());
    };
    const watchers = [
      watch<[string, string]>("message", onMsg),
      watch<[string, string]>("changed", (event) => {
        if (event[0] === sessionSpace) {
          onMsg(event);
          safe(loadMembers());
        }
      }),
      watch<string>("history-changed", (source) => {
        if (source === sessionSpace) void Promise.allSettled([reload(), loadMembers()]);
      }),
      watch<CallSignal>("call", onCall),
      watch<TypingSignal>("typing", (e) => { if (e.space === sessionSpace) onTyping(e); }),
      watch<[string, [string, number][]]>("status", ([source, values]) => {
        if (source !== sessionSpace) return;
        const st = new Map(values);
        setMsgs((all) => all.map((m) => {
          const status = st.get(m.id);
          if (status === undefined || status === m.status) return m;
          if (m.media?.kind !== "voice") return { ...m, status };
          m.status = status;
          return m;
        }));
        safe(loadChats());
      }),
    ];
    void Promise.all(watchers).then(() => {
      if (!isCurrent()) return;
      void Promise.allSettled([reload(), loadMembers(), loadCalls()]);
      pollPeers();
    });
    // MLS joins/presence aren't always chat events. Poll only for the active,
    // visible account; come back immediately when the window returns.
    const timer = setInterval(() => {
      if (!document.hidden && isCurrent()) { pollPeers(); safe(loadMembers()); }
    }, 3000);
    callSessionPoll = window.setInterval(pollCallSession, 3000);
    const reconnect = singleFlight(async () => {
      if (!isCurrent() || document.hidden || archiveOnly()) return;
      try {
        await invoke("sync_now");
        if (!isCurrent() || document.hidden) return;
        await Promise.allSettled([reload(), loadMembers(), refreshRegistration(sessionSpace)]);
      } catch (e) {
        // A transport outage alone does NOT invalidate the unlocked session.
        if (isCurrent() && !document.hidden && errText(e) === "locked") await p.onRecover().catch(() => {});
      }
    });
    const onVis = () => {
      setVisible(!document.hidden);
      if (!android) void invoke("set_visible", { v: !document.hidden }).catch(() => {});
      if (!document.hidden) void reconnect();
    };
    document.addEventListener("visibilitychange", onVis);
    addEventListener("online", reconnect);
    addEventListener("pageshow", reconnect);
    // On a wide screen the chat stays beside the list, so Back leaves the archive.
    const onBack = () => (chatOpen() && !(wide() && arch()) ? setChatOpen(false) : setArch(false));
    addEventListener("popstate", onBack);
    const onWide = () => setWide(wideQuery.matches);
    const onFocus = () => setFocused(true);
    const onBlur = () => setFocused(false);
    wideQuery.addEventListener("change", onWide);
    addEventListener("focus", onFocus);
    addEventListener("blur", onBlur);
    let lastInput = Date.now(), present: boolean | null = null;
    const updatePresent = () => {
      if (android || !isCurrent()) return;
      const v = !document.hidden && document.hasFocus() && Date.now() - lastInput < 5 * 60_000;
      if (v !== present) { present = v; void invoke("set_present", { v }).catch(() => {}); }
    };
    const onInput = () => { lastInput = Date.now(); updatePresent(); };
    const presentEvents = ["focus", "blur", "visibilitychange", "pointermove", "pointerdown", "keydown", "wheel"];
    const presentHandler = (e: string) => e === "focus" || e === "blur" || e === "visibilitychange" ? updatePresent : onInput;
    for (const e of presentEvents) addEventListener(e, presentHandler(e), true);
    const presentTimer = setInterval(updatePresent, 30_000);
    updatePresent();
    onCleanup(() => {
      clearInterval(timer);
      clearInterval(callSessionPoll);
      clearInterval(presentTimer);
      document.removeEventListener("visibilitychange", onVis);
      removeEventListener("online", reconnect);
      removeEventListener("pageshow", reconnect);
      removeEventListener("popstate", onBack);
      for (const unlisten of tasks) unlisten();
      wideQuery.removeEventListener("change", onWide);
      removeEventListener("focus", onFocus);
      removeEventListener("blur", onBlur);
      for (const e of presentEvents) removeEventListener(e, presentHandler(e), true);
    });
  });

  const preview = (r: ChatRow) => {
    const l = r.last;
    if (l?.service) return serviceText(l);
    return l ? (l.mine ? "Вы: " : !r.id && !l.call ? `${authorName(l)}: ` : "") + (l.call ? callLabel(l.call) : l.media ? label(l.media) : l.sticker ? `${l.text} Стикер` : l.text) : "Сообщений пока нет";
  };
  // Messages of all chats matching the search, asked after a short pause.
  const [hits, setHits] = createSignal<{ chat: string; id: string; author: string; text: string; ts: number }[]>([]);
  createEffect(() => {
    const q = find()?.trim();
    if (!q || archiveOnly()) return setHits([]);
    const t = setTimeout(() => invoke<ReturnType<typeof hits>>("search_all", { q }).then((h) => find()?.trim() === q && setHits(h), () => {}), 300);
    onCleanup(() => clearTimeout(t));
  });
  const folders = useFolders(() => p.space.id, rows, (id) => chatName(id));
  const sortedRows = () => {
    const q = fold(find()?.trim() ?? "");
    // A search looks everywhere, the archive included.
    return rows().filter((r) => (q ? fold(`${chatName(r.id)} ${preview(r)}`).includes(q) : r.archived === arch() && (arch() || folders.match(r))))
      .sort((a, b) => (a.pin ?? Infinity) - (b.pin ?? Infinity) || (b.last?.ts ?? 0) - (a.last?.ts ?? 0));
  };
  const chatName = (id: string) => {
    if (!id) return groupName();
    const row = rows().find((r) => r.id === id);
    return memberOf(id)?.name || row?.name || (row?.readOnly ? "Собеседник" : nameOf(id));
  };
  const titles = { chats: "Чаты", people: "Контакты", groups: "Группы", calls: "Звонки", settings: "Настройки" };
  const [drawer, setDrawer] = createSignal(false);
  let chatFilter: HTMLInputElement | undefined;
  let menuTrigger: HTMLButtonElement | undefined;
  let closeMenu: () => void = () => setDrawer(false);
  const openMenu = (e: MouseEvent & { currentTarget: HTMLButtonElement }) => {
    menuTrigger = e.currentTarget;
    setDrawer(true);
  };
  // Remember the previous appearance so a round trip can restore System or AMOLED.
  let priorTheme: string | undefined;
  const go = (target: Tab) => {
    setDrawer(false);
    if (target === "settings") return openSettings();
    setTab(target);
    setChatOpen(false);
    setArch(false);
    setFind(undefined);
  };
  onMount(() => {
    const shortcut = (e: KeyboardEvent) => {
      if (e.key === "Escape" && drawer()) {
        e.preventDefault();
        e.stopImmediatePropagation();
        closeMenu();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "k" && !document.querySelector(".overlay, .modal")) {
        e.preventDefault();
        go("chats");
        queueMicrotask(() => chatFilter?.focus());
      }
    };
    addEventListener("keydown", shortcut, true);
    onCleanup(() => removeEventListener("keydown", shortcut, true));
  });
  const navItem = (t: Tab, label: string, Icon: typeof Users, navigate = go) => (
    <button classList={{ nav: true, active: t === "settings" ? settings() : tab() === t }}
      aria-current={t !== "settings" && tab() === t ? "page" : undefined}
      aria-haspopup={t === "settings" ? "dialog" : undefined}
      onClick={() => navigate(t)} title={label}>
      <Icon size={22} aria-hidden="true" />
      <span>{label}</span>
      <Show when={t === "chats" && unread()}><b class="badge">{unread()}</b></Show>
    </button>
  );
  const conversations = (navigate = go) => <>
    {navItem("chats", "Чаты", MessageCircle, navigate)}
    <Show when={!archiveOnly()}>
      {navItem("people", titles.people, Contact, navigate)}
      {navItem("groups", titles.groups, Users, navigate)}
      {navItem("calls", titles.calls, Phone, navigate)}
    </Show>
  </>;
  function MainMenu() {
    let sheet!: HTMLDivElement;
    const [accountsOpen, setAccountsOpen] = createSignal(false);
    let next: (() => void) | undefined;
    const finish = () => {
      setDrawer(false);
      if (next) next();
      else menuTrigger?.focus({ preventScroll: true });
    };
    // Pop this layer before the destination can push its own Back entry.
    const pop = android ? useBack(finish) : finish;
    closeMenu = () => pop();
    const navigate = (t: Tab, after?: () => void) => {
      next = () => { go(t); after?.(); };
      pop();
    };
    const changeAccount = (id?: string) => {
      accountAction(() => {
        next = id ? () => switchAccount(id) : addAccount;
        pop();
      });
    };
    const me = () => members().find((m) => m.me);
    const system = matchMedia("(prefers-color-scheme: dark)");
    const [systemDark, setSystemDark] = createSignal(system.matches);
    const changed = () => setSystemDark(system.matches);
    const dark = (t: string) => t === "dark" || t === "amoled" || (t === "system" && systemDark());
    const toggleTheme = () => {
      const current = p.theme;
      const target = priorTheme && dark(priorTheme) !== dark(current) ? priorTheme : dark(current) ? "light" : "dark";
      priorTheme = current;
      look(target, p.accent);
    };
    onMount(() => {
      system.addEventListener("change", changed);
      sheet.querySelector<HTMLButtonElement>(android ? ".sheet-close" : ".nav.active")
        ?.focus({ preventScroll: true });
      onCleanup(() => {
        system.removeEventListener("change", changed);
        closeMenu = () => setDrawer(false);
      });
    });
    const MenuContents = () => (
      <>
          <div id="drawer-accounts" class="sheet-accounts" role="group" aria-label="Аккаунты на этом устройстве"
            hidden={!accountsOpen() || archiveOnly()}>
            <Show when={accountsOpen() && !archiveOnly()}>
              <For each={accountRows()}>
                {(account, i) => (
                  <button class="nav account-option" type="button" aria-current={account.id === accountId() ? "true" : undefined}
                    disabled={account.id === p.space.id} onClick={() => changeAccount(account.id)}>
                    <span class="account-letter" aria-hidden="true">{Array.from(accountLabel(account.id, i(), account.id === p.space.id ? myName() : null))[0]}</span>
                    <b class="ellipsis">{accountLabel(account.id, i(), account.id === p.space.id ? myName() : null)}</b>
                    <Show when={account.id === accountId()}><Check size={18} aria-hidden="true" /></Show>
                  </button>
                )}
              </For>
              <button class="nav account-option" type="button" onClick={() => changeAccount()}><Plus size={20} aria-hidden="true" /><span>Добавить аккаунт</span></button>
            </Show>
          </div>
          <nav aria-label="Разделы">
            {conversations(navigate)}
            <Show when={archived().length}>
              <button class="nav" onClick={() => navigate("chats", openArch)}><Archive size={20} aria-hidden="true"/><span>Архив</span></button>
            </Show>
          </nav>
          <div class="sheet-actions">
            {navItem("settings", titles.settings, Settings, navigate)}
            <button class="nav" role="switch" aria-checked={dark(p.theme)} onClick={toggleTheme}>
              <Moon size={20} aria-hidden="true" /><span>Ночная тема</span><i class="sheet-switch" aria-hidden="true" />
            </button>
          </div>
          <div class="sheet-brand"><img src={logo} alt="" width={20} height={20} />Mycel</div>
      </>
    );
    return (
      <div classList={{ overlay: true, "nav-shade": true, "nav-shade--android": android }} onClick={closeMenu}>
        <div ref={sheet} classList={{ "navigation-sheet": true, "navigation-sheet--android": android }}
          role="dialog" aria-modal="true" aria-label="Главное меню"
          onClick={(e) => e.stopPropagation()} onKeyDown={menuKeys}>
          <div class="sheet-head">
            <button class="sheet-profile" disabled={archiveOnly()} title={archiveOnly() ? undefined : "Профиль"}
              onClick={() => navigate("settings", () => openSub("Профиль"))}>
              <Show when={!archiveOnly() && me()} fallback={<img src={logo} alt="" width={52} height={52} />}>
                {(m) => <Avatar id={m().id} />}
              </Show>
              <b class="ellipsis">{archiveOnly() ? p.space.name : me()?.name || "Без имени"}</b>
              <Show when={!archiveOnly()} fallback={<span class="muted small">Только чтение</span>}><NetDot n={peers()} /></Show>
            </button>
            <div class="sheet-head-controls">
              <button class="icon sheet-close" aria-label="Закрыть меню" onClick={closeMenu}><X size={20} /></button>
              <Show when={!archiveOnly()}>
                <button type="button" class="icon" aria-label="Аккаунты" aria-expanded={accountsOpen()}
                  aria-controls="drawer-accounts" title="Переключить аккаунт" onClick={() => setAccountsOpen(!accountsOpen())}>
                  <ChevronDown size={22} classList={{ rotated: accountsOpen() }} />
                </button>
              </Show>
            </div>
          </div>
          <Show when={android} fallback={<MenuContents />}>
            <div class="sheet-scroll"><MenuContents /></div>
          </Show>
        </div>
      </div>
    );
  }
  return (
    <div class="app" classList={{ "chat-open": chatOpen() }}>
      <nav class="rail" aria-label="Разделы" inert={settings() || drawer()}>{conversations()}{navItem("settings", titles.settings, Settings)}</nav>
      <Show when={drawer()}><MainMenu /></Show>

      <section class="panel" inert={settings() || drawer()}>
        <Show when={release()}>
          {(r) => (
            <div class="update-banner">
              <span class="grow">Доступна версия {r().version}</span>
              <button disabled={progress() !== null} onClick={() => installUpdate(r())}>
                {progress() === null ? "Обновить" : `${progress()}%`}
              </button>
              <button class="icon" onClick={() => setRelease(null)} title="Позже"><X size={18} /></button>
            </div>
          )}
        </Show>
        <header class="bar panel-head" classList={{ "list-head": tab() === "chats" && !arch() }}>
          <Show when={tab() === "chats" && arch()} fallback={
            <button class="icon menu-toggle desktop-only" aria-label="Главное меню" aria-expanded={drawer()} aria-haspopup="dialog" onClick={openMenu}><Menu size={23} /></button>
          }>
            <button class="icon" onClick={() => history.back()} title="Назад"><ArrowLeft size={22} /></button>
          </Show>
          <Show when={tab() === "chats" && !arch()} fallback={
            <>
              <h2 class="ellipsis">{tab() === "chats" ? "Архив" : titles[tab()]}</h2>
              <Show when={!archiveOnly()}><NetDot n={peers()} /></Show>
            </>
          }>
            <div class="mobile-brand">
              <img width={32} height={32} src={logo} alt="" />
              <h2>Mycel</h2>
              <Show when={!archiveOnly()}><NetDot n={peers()} /></Show>
              <button class="icon menu-toggle" aria-label="Главное меню" aria-expanded={drawer()} aria-haspopup="dialog" onClick={openMenu}><EllipsisVertical size={22} /></button>
            </div>
            <div class="chat-find">
              <Search size={18} aria-hidden="true" />
              <input ref={chatFilter} aria-label="Поиск чатов и сообщений" placeholder="Поиск" enterkeyhint="search"
                value={find() ?? ""} onInput={(e) => setFind(e.currentTarget.value || undefined)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.stopPropagation();
                    setFind(undefined);
                    e.currentTarget.blur();
                  }
                  if (e.key === "Enter" && !e.isComposing && sortedRows().length) {
                    const result = sortedRows()[0];
                    setFind(undefined);
                    void openChat(result.id);
                  }
                }} />
              <Show when={find()}><button class="icon" title="Очистить поиск" onClick={() => { setFind(undefined); chatFilter?.focus(); }}><X size={18} /></button></Show>
            </div>
            <Show when={!archiveOnly()}><button class="icon desktop-only compose-shortcut" aria-label="Новый чат" onClick={() => setTab("people")}><SquarePen size={20} /></button></Show>
          </Show>
        </header>

        <Switch>
          <Match when={tab() === "chats"}>
            <Show when={!arch() && find() === undefined && !archiveOnly()}><folders.Bar /></Show>
            <folders.Dialogs />
            <div class="scroll chat-index" aria-label="Чаты">
              <Show when={archiveOnly() && !arch() && find() === undefined}>
                <p class="muted small pad">Переписка из резервной копии</p>
              </Show>
              <Show when={!arch() && !find()?.trim() && archived().length}>
                <button class="row chat-row" onClick={openArch}>
                  <div class="avatar archive"><Archive size={24} /></div>
                  <div class="grow">
                    <div class="row-top"><b class="ellipsis">Архив</b></div>
                    <div class="row-bottom">
                      <span class="muted ellipsis">{archived().map((r) => chatName(r.id)).join(", ")}</span>
                      <Show when={sum(archived())}><b class="badge off">{sum(archived())}</b></Show>
                    </div>
                  </div>
                </button>
              </Show>
              <Show when={!arch() && !find()?.trim()}>
                <SpaceRows current={p.space.id} personal={SIMPLE_NAME} last={spaceLast} onEnter={enterSpace} />
              </Show>
              <For each={sortedRows()} fallback={<Show when={!loaded()}>
                <For each={[1, 0.8, 0.6, 0.4]}>{(o) => <div class="row chat-row skeleton" style={{ opacity: o }}><i class="avatar" /><div class="grow"><i /><i /></div></div>}</For>
              </Show>}>
                {(r) => {
                  const l = () => r.last;
                  const draft = () => getDraft(draftKey(r.id));
                  const name = () => chatName(r.id);
                  const dx = () => (rowSwipe()?.id === r.id ? rowSwipe()!.dx : 0);
                  return (
                    // A held or slid touch must not end in a click on the row or on the menu's backdrop.
                    <button class="row chat-row" aria-current={wide() && chat() === r.id ? "true" : undefined}
                      classList={{ active: wide() && chat() === r.id, unread: !!r.unread, pinned: r.pin !== null }} onClick={() => !rowHeld && openChat(r.id)}
                      onContextMenu={(e) => rowContext(e, r.id)}
                      onPointerDown={(e) => rowPress(e, r.id)} onPointerMove={(e) => rowMove(e, r.id)} onPointerUp={(e) => rowRelease(e, r)} onPointerCancel={(e) => rowRelease(e, r)}
                      onTouchEnd={(e) => rowHeld && e.preventDefault()}
                      style={dx() ? { transform: `translateX(${dx()}px)`, transition: "none" } : {}}>
                      <Show when={dx()}>
                        <span class="swipe-archive" style={{ opacity: Math.min(1, -dx() / 70) }}>{r.archived ? <ArchiveRestore size={22} /> : <Archive size={22} />}</span>
                      </Show>
                      {r.id ? <Avatar id={r.id} dot /> : <div class="avatar group"><Users size={20} /></div>}
                      <div class="grow">
                        <div class="row-top">
                          <b class="ellipsis">{name()}</b>
                          <Show when={r.muted}><BellOff size={14} class="muted" /></Show>
                          <small class="when">
                            <Show when={l()?.mine && !l()!.call}>{l()!.status === 2 ? <CheckCheck size={16} /> : l()!.status === 1 ? <Check size={16} /> : <Clock size={14} />}</Show>
                            {l() ? when(l()!.ts) : ""}
                          </small>
                        </div>
                        <div class="row-bottom">
                          <span class="muted ellipsis">{draft() ? <><span class="draft">Черновик:</span> {rich(draft()!)}</> : rich(preview(r))}</span>
                          <Show when={r.pin !== null}><Pin size={15} class="muted pin-mark" aria-label="Закреплён" /></Show>
                          <Show when={r.mention}><b class="badge" title="Вас упомянули">@</b></Show>
                          <Show when={r.unread}><b class="badge" classList={{ off: r.muted }}>{r.unread}</b></Show>
                        </div>
                      </div>
                    </button>
                  );
                }}
              </For>
              <Show when={!archiveOnly() && !arch() && find() === undefined}>
                <UsernameBanner onOpen={() => openSettings("Профиль")} />
              </Show>
              <Show when={!rows().length}><p class="muted small pad">{archiveOnly() ? "В этой копии нет переписки" : "Новый чат: «Контакты» → нажмите на человека → «Написать». Добавить человека — там же"}</p></Show>
              <Show when={hits().length}>
                <p class="muted small pad">Сообщения</p>
                <For each={hits()}>{(h) => (
                  <button class="row chat-row" onClick={() => { setFind(undefined); openChat(h.chat).then(() => setNotificationTarget({ space: p.space.id, chat: h.chat, message: h.id })); }}>
                    <div class="grow">
                      <div class="row-top"><b class="ellipsis">{chatName(h.chat)}</b><span class="muted small">{when(h.ts)}</span></div>
                      <span class="muted ellipsis">{h.author ? `${h.author}: ` : ""}{snippet(h.text, find()?.trim() ?? "")}</span>
                    </div>
                  </button>
                )}</For>
              </Show>
              <Show when={find()?.trim() && !sortedRows().length}><p class="muted small pad">Ничего не найдено</p></Show>
              <Show when={find()?.trim()}>
                <Show when={!archiveOnly()}><DirSearch q={find()!} onOpen={(id) => (setFind(undefined), loadChats(), openChat(id))} /></Show>
              </Show>
              <Show when={arch() && !find()?.trim() && !archived().length}><p class="muted small pad">Архив пуст</p></Show>
            </div>
            <Show when={!archiveOnly() && !arch()}><button class="fab" onClick={() => setTab("people")} title="Новый чат"><Pencil size={22} /></button></Show>
            <Show when={rows().find((r) => r.id === rowShown()?.id)}>
              {(r) => {
                const full = () => rows().filter((x) => x.pin !== null).length >= 5;
                return (
                  // Android may send its own long-press contextmenu after ours has opened the menu.
                  <div class="overlay" classList={{ leaving: rowLeaving() }} onClick={() => setRowMenu(undefined)} onContextMenu={(e) => (e.preventDefault(), rowHeld || setRowMenu(undefined))}>
                    <div class="menu" style={at(rowShown()!, 240, 200)}>
                      <Show when={!r().archived}>
                        <button disabled={r().pin === null && full()} onClick={() => setFlag("set_pinned", r().id, r().pin === null)}>
                          {r().pin === null ? <Pin size={16} /> : <PinOff size={16} />} {r().pin !== null ? "Открепить" : full() ? "Закреплено уже 5" : "Закрепить"}
                        </button>
                      </Show>
                      <button onClick={() => setFlag("set_archived", r().id, !r().archived)}>
                        {r().archived ? <ArchiveRestore size={16} /> : <Archive size={16} />} {r().archived ? "Из архива" : "В архив"}
                      </button>
                      <button onClick={() => setFlag("set_muted", r().id, !r().muted)}>
                        {r().muted ? <Bell size={16} /> : <BellOff size={16} />} {r().muted ? "Со звуком" : "Без звука"}
                      </button>
                      <Show when={r().unread}>
                        <button onClick={() => invoke("mark_read", { chat: r().id }).then(loadChats, (e) => toast("Не удалось отметить: " + errText(e)))}>
                          <CheckCheck size={16} /> Отметить прочитанным
                        </button>
                      </Show>
                    </div>
                  </div>
                );
              }}
            </Show>
          </Match>
          <Match when={tab() === "calls"}>
            <Calls calls={callList()} onCall={startCall} onJoin={acceptCall} inCall={!!active()} />
          </Match>
          <Match when={tab() === "people"}>
            <People members={members()} simple={simple() && personal()} onWrite={openChat} onProfile={setProfile} onCall={(id, v) => startCall(v, id)} inCall={!!active()} />
          </Match>
          <Match when={tab() === "groups"}>
            <div class="scroll">
              <NewGroup people={members()} onEnter={enterSpace} />
              {/* The open space, if it is a group, then the others. */}
              <Show when={!personal()}>
                <button class="row chat-row" onClick={() => openChat("")}>
                  <div class="avatar group"><Users size={20} /></div>
                  <div class="grow">
                    <div class="row-top"><b class="ellipsis">{groupName()}</b></div>
                    <Show when={rows().find((r) => !r.id)}>{(r) => <div class="row-bottom"><span class="muted ellipsis">{rich(preview(r()))}</span></div>}</Show>
                  </div>
                </button>
              </Show>
              <SpaceRows current={p.space.id} personal={SIMPLE_NAME} groupsOnly last={spaceLast} onEnter={enterSpace} />
            </div>
          </Match>
        </Switch>
      </section>

      <Show when={settings()}>
        <SettingsShell page={sub()} android={android} back={() => setSub("")} close={closeSettings}>
            <Show when={sub()} fallback={
              <div class="settings-home">
                <Show when={!archiveOnly()}>
                <button class="row me-card" onClick={() => openSub("Профиль")}>
                  <Show when={members().find((m) => m.me)}>{(me) => <Avatar id={me().id} />}</Show>
                  <div class="grow">
                    <b class="ellipsis">{members().find((m) => m.me)?.name ?? "Без имени"}</b>
                    <div class="muted small">Имя и аватар<Username id="" me /></div>
                  </div>
                </button>
                </Show>
                <div class="settings-index">
                  <For each={settingsGroups()}>{(group) => (
                    <section class="settings-group" aria-label={group.title}>
                      <h3>{group.title}</h3>
                      <div class="settings-list">
                        <For each={group.rows}>{([title, Icon, hint]) => (
                          <button class="row item" onClick={() => openSub(title)}>
                            <Icon size={22} aria-hidden="true" />
                            <div class="grow"><b>{title}</b><span class="muted small">{hint}</span></div>
                            <ChevronRight size={17} class="muted" aria-hidden="true" />
                          </button>
                        )}</For>
                      </div>
                    </section>
                  )}</For>
                </div>
              </div>
            }>
              <div class="settings-detail">
                <Switch>
                  <Match when={sub() === "Профиль"}>
                    <ProfileForm submit="Сохранить" />
                    <UsernameSettings space={p.space.id} />
                  </Match>
                  <Match when={sub() === "Аккаунты"}>
                  <Accounts current={accountId() ?? ""} accounts={accountRows()} myName={p.space.name === SIMPLE_NAME ? myName() : undefined}
                    onEnter={switchAccount} onAdd={addAccount} onRemove={setDeleteAccount} />
                  <Show when={deleteAccount()}>
                    {(account) => <RemoveSpace account space={account()} onClose={() => setDeleteAccount()} onDone={() => {
                      const current = account().id === p.space.id;
                      setDeleteAccount();
                      if (current) p.onLeave();
                      else p.refresh();
                    }} />}
                  </Show>
                  </Match>
                  <Match when={sub() === "Оформление"}>
                    <h3>Тема</h3>
                    <div class="segmented">
                      <For each={[["system", "Как в системе"], ["light", "Светлая"], ["dark", "Тёмная"], ["amoled", "Чёрная"]]}>
                        {([v, label]) => (
                          <button classList={{ active: p.theme === v }} onClick={() => look(v, p.accent)}>{label}</button>
                        )}
                      </For>
                    </div>
                    <h3>Цвет акцента</h3>
                    <div class="swatches">
                      <For each={[["amber", "#e8a33d", "Янтарный"], ["blue", "#3b82f6", "Синий"], ["green", "#2fa86a", "Зелёный"], ["red", "#e0523f", "Красный"], ["purple", "#8b5cf6", "Фиолетовый"], ["pink", "#e0559c", "Розовый"]]}>
                        {([v, c, label]) => (
                          <button class="swatch" classList={{ active: p.accent === v }} style={{ background: c }} aria-label={label} aria-pressed={p.accent === v} onClick={() => look(p.theme, v)} />
                        )}
                      </For>
                    </div>
                    <Appearance theme={p.theme} />
                  </Match>
                  <Match when={sub() === "Голос и видео"}>
                    <VoiceSettings />
                  </Match>
                  <Match when={sub() === "Связь"}>
                    <NetStatus space={p.space} />
                    <label class="check">
                      <input type="checkbox" checked={n0(p.space.id)} onChange={(e) => {
                        localStorage.setItem(sk("n0", p.space.id), e.currentTarget.checked ? "1" : "0");
                        reopen(p.space.id).catch((e) => toast(errText(e)));
                      }} />
                      Публичные серверы связи n0 (Европа, США, Азия)
                    </label>
                    <p class="muted">Помогают устройствам из разных сетей найти друг друга. Сами сообщения после этого идут напрямую, а через сервер — только если напрямую не получилось. Когда {simple() ? "" : "в пространстве есть якорь или "}добавлен резервный сервер, связь идёт только через них, а n0 нужен лишь чтобы находить адреса.</p>
                    <RelaySettings space={p.space} />
                    <MailboxSettings space={p.space} />
                    <Show when={!android && !simple()}>
                      <AnchorSettings space={p.space} />
                    </Show>
                  </Match>
                  <Match when={sub() === "Уведомления"}>
                    <NotificationSettings />
                  </Match>
                  <Match when={sub() === "Приложение"}>
                    <AppSettings />
                  </Match>
                  <Match when={sub() === "Конфиденциальность"}>
                    <PrivacySettings space={p.space.id} reopen={() => reopen(p.space.id)} />
                  </Match>
                  <Match when={sub() === "Вход"}>
                    <LoginSettings space={p.space} refresh={p.refresh} />
                  </Match>
                  <Match when={sub() === "Устройства"}>
                    <Devices />
                  </Match>
                  <Match when={sub() === "Резервная копия"}>
                    <BackupSettings chats={rows().map((r) => r.id)} />
                  </Match>
                  <Match when={sub() === "Другие способы"}>
                    <ModeSettings />
                  </Match>
                  <Match when={true}>
                    <h3>{simple() ? "Данные" : `Пространство «${p.space.name}»`}</h3>
                    <p class="muted">Зашифрованная база хранится здесь:</p>
                    <code class="path">{p.dir}</code>
                    <div class="actions">
                      <button onClick={() => accountAction(p.onLeave)}><LogOut size={18} /> К списку аккаунтов и пространств</button>
                      <button class="danger" onClick={() => setDel(true)}><Trash2 size={18} /> Удалить с этого устройства</button>
                    </div>
                    <Show when={del()}>
                      <RemoveSpace space={p.space} onClose={() => setDel(false)} onDone={p.onLeave} />
                    </Show>
                  </Match>
                </Switch>
              </div>
            </Show>
        </SettingsShell>
      </Show>
      <Show when={android && notifySetup()}><NotifySetup /></Show>

      <Show when={!(personal() && !chat()) && { c: chat() }} keyed
        fallback={<section class="chat" inert={settings() || drawer()}><div class="msgs"><p class="empty muted">Выберите чат или контакт</p></div></section>}>
        {(k) => (
          <Chat obscured={settings() || drawer()} chat={k.c} title={chatName(k.c)} readOnly={archiveOnly() || !!rows().find((r) => r.id === k.c)?.readOnly} msgs={msgs()} members={members().length} me={members().find((m) => m.me)?.id ?? ""} admin={members().some((m) => m.me && m.admin)}
            peers={peers()} back={() => history.back()} reload={reload} inCall={!!active()} onCall={(v) => startCall(v)} callErr={callErr()}
            openChat={openChat} onJoin={acceptCall} muted={!!rows().find((r) => r.id === k.c)?.muted} onMute={toggleMute}
            notificationTarget={notificationTarget()?.chat === k.c ? notificationTarget() : undefined}
            onNotificationJumped={(target) => { if (notificationTarget() === target) setNotificationTarget(undefined); }}
            onProfile={() => setProfile(k.c)} onMention={setProfile} onDelete={() => deleteChat(k.c, false)} />
        )}
      </Show>
      <Show when={profile()} keyed>
        {(id) => (
          <Profile id={id} inCall={!!active()} onClose={() => setProfile()} onDelete={(c) => deleteChat(id, c)}
            onWrite={() => (setProfile(), openChat(id))} onCall={(v) => (setProfile(), startCall(v, id))} />
        )}
      </Show>
      <Show when={people().some((m) => m.me && !m.name)}>
        <div class="modal">
          <div class="card dialog">
            <h3>Как вас зовут?</h3>
            <p class="muted small">Имя и аватар увидят другие участники. Поменять можно в Настройках.</p>
            <ProfileForm submit="Готово" />
          </div>
        </div>
      </Show>
      <Show when={active()}>
        <CallScreen a={active()!} space={p.space.id} waitingMs={callWaiting()} tiles={tiles()} media={media!} onEnd={endCall} />
      </Show>
    </div>
  );
}

/** A person's profile, like Telegram's: opened from the chat header and from «Контакты». */
function Profile(p: { id: string; inCall: boolean; onClose: () => void; onWrite: () => void; onCall: (video: boolean) => void; onDelete: (contact: boolean) => void }) {
  const m = () => memberOf(p.id);
  const [code, setCode] = createSignal<{ link: string; svg: string }>();
  const [err, setErr] = createSignal("");
  const showCode = () => (code() ? setCode() : invoke<{ link: string; svg: string }>("safety_code", { id: p.id }).then(setCode, (e) => setErr(errText(e))));
  return (
    <div class="modal" onClick={p.onClose}>
      <div class="card dialog profile" onClick={(e) => e.stopPropagation()}>
        <Avatar id={p.id} dot />
        <h3>{nameOf(p.id)}</h3>
        <div class="muted small" classList={{ online: !!m()?.online }}>{presence(m())}<Username id={p.id} /></div>
        <button onClick={p.onWrite}><MessageCircle size={18} /> Написать</button>
        <button disabled={p.inCall} onClick={() => p.onCall(false)}><Phone size={18} /> Позвонить</button>
        <button disabled={p.inCall} onClick={() => p.onCall(true)}><Video size={18} /> Видеозвонок</button>
        <button onClick={showCode}><ShieldCheck size={18} /> Код безопасности</button>
        <Show when={code()}>
          {(c) => (
            <>
              <div class="qr" innerHTML={c().svg} />
              <code class="path">{c().link}</code>
              <p class="muted small">Сверьте код с собеседником лично; отметить проверенным можно в «Контактах»</p>
            </>
          )}
        </Show>
        <Show when={err()}><p class="error">{err()}</p></Show>
        <button class="del" onClick={() => p.onDelete(false)}><Trash2 size={18} /> Удалить чат</button>
        <button class="del" onClick={() => p.onDelete(true)}><UserMinus size={18} /> Удалить контакт</button>
      </div>
    </div>
  );
}

function People(p: { members: Member[]; simple: boolean; onWrite: (id: string) => void; onProfile: (id: string) => void; onCall: (id: string, video: boolean) => void; inCall: boolean }) {
  const [inv, setInv] = createSignal<{ link: string; svg: string }>();
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal("");
  const [copied, setCopied] = createSignal(false);
  const amAdmin = () => p.members.some((m) => m.me && m.admin);
  const amOwner = () => p.members.some((m) => m.me && m.owner);
  const shown = () => p.members.filter((m) => !m.removed);
  // Verified members on this device: name (or short id) -> safety code; "!" = the key changed since.
  const vKey = `verified:${spaceId}`;
  const readVer = (): Record<string, string> => {
    try {
      return JSON.parse(localStorage.getItem(vKey) ?? "{}");
    } catch {
      return {};
    }
  };
  const [ver, setVer] = createSignal(readVer());
  const saveVer = (v: Record<string, string>) => (localStorage.setItem(vKey, JSON.stringify(v)), setVer(v));
  const vName = (m: Member) => m.name ?? m.id;
  const [codes, setCodes] = createSignal<Record<string, string>>({});
  const codeOf = async (id: string) => {
    const c = codes()[id] ?? (await invoke<{ link: string; svg: string }>("safety_code", { id })).link;
    setCodes({ ...codes(), [id]: c });
    return c;
  };
  // A verified name whose device now gives another code (new device or key): drop the mark, warn.
  createEffect(() => {
    for (const m of p.members) {
      const v = untrack(ver)[vName(m)];
      if (!m.me && v && v !== "!")
        codeOf(m.id).then((c) => c !== v && saveVer({ ...readVer(), [vName(m)]: "!" })).catch(() => {});
    }
  });
  const status = (m: Member) => {
    const v = ver()[vName(m)];
    return v === "!" ? "changed" : v && v === codes()[m.id] ? "ok" : "";
  };
  const [safe, setSafe] = createSignal<{ m: Member; link: string; svg: string; err?: string }>();
  const openSafe = async (m: Member) => {
    if (safe()?.m.id === m.id) return setSafe();
    try {
      const s = await invoke<{ link: string; svg: string }>("safety_code", { id: m.id });
      setCodes({ ...codes(), [m.id]: s.link });
      setSafe({ m, ...s });
    } catch (e) {
      setErr(errText(e));
    }
  };
  const markSafe = (on: boolean) => {
    const s = safe()!, v = readVer();
    if (on) v[vName(s.m)] = s.link;
    else delete v[vName(s.m)];
    saveVer(v);
  };
  const scanSafe = async () => {
    try {
      const got = (await scanQr()).trim();
      if (got === safe()!.link) markSafe(true), setSafe({ ...safe()!, err: undefined });
      else setSafe({ ...safe()!, err: "Коды не совпадают: возможна подмена собеседника" });
    } catch (e) {
      if (errText(e) !== "cancelled") setSafe({ ...safe()!, err: errText(e) });
    }
  };
  const invite = async () => {
    setBusy(true);
    setErr("");
    try {
      setInv(await invoke<{ link: string; svg: string }>(p.simple ? "contact_invite" : "invite"));
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };
  const [got, setGot] = createSignal("");
  const accept = async () => {
    setBusy(true);
    setErr("");
    try {
      await invoke("join", { link: got() });
      setGot("");
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };
  const copy = async () => {
    await navigator.clipboard.writeText(inv()!.link);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  return (
    <div class="scroll">
      <div class="pad">
        <button class="primary" disabled={!(p.simple || amAdmin()) || busy()} onClick={invite}>
          <UserPlus size={18} /> {busy() ? "Готовим ссылку…" : p.simple ? "Добавить контакт" : simple() ? "Пригласить в группу" : "Пригласить"}
        </button>
        <Show when={!p.simple && !amAdmin()}>
          <p class="muted small">Приглашать может только администратор</p>
        </Show>
        <Show when={!p.simple && amAdmin() && !amOwner()}>
          <p class="muted small">Вступление по вашей ссылке подтверждает создатель группы — он должен быть в сети</p>
        </Show>
        <Show when={p.simple && !inv()}>
          <p class="muted small">Покажите QR или отправьте ссылку человеку — когда он её примет, вы появитесь друг у друга в контактах</p>
          <div class="row">
            <input class="grow" placeholder="Или вставьте ссылку, которую прислали вам" value={got()} onInput={(e) => setGot(e.currentTarget.value)} />
            <button disabled={busy() || !got().trim()} onClick={accept}><Link size={18} /> Принять</button>
          </div>
        </Show>
        <Show when={err()}><p class="error">{err()}</p></Show>
        <Show when={inv()}>
          <div class="card invite">
            <div class="qr" innerHTML={inv()!.svg} />
            <p class="muted small">{p.simple ? "Ссылка одноразовая: для одного человека. Других ваших контактов он не увидит" : "Ссылка одноразовая: по ней сможет вступить один человек"}</p>
            <code class="path">{inv()!.link}</code>
            <button onClick={copy}>{copied() ? <Check size={18} /> : <Copy size={18} />} {copied() ? "Скопировано" : "Копировать"}</button>
          </div>
        </Show>
        <Show when={safe()}>
          {(s) => (
            <div class="card invite">
              <b>Код безопасности · {nameOf(s().m.id)}</b>
              <div class="qr" innerHTML={s().svg} />
              <code class="path">{s().link}</code>
              <p class="muted small">Сверьте код с собеседником лично или отсканируйте его QR: совпадает — значит, на связи именно его устройство</p>
              <Show when={android}><button onClick={scanSafe}><Camera size={18} /> Сканировать QR собеседника</button></Show>
              <Show when={status(s().m) === "ok"} fallback={<button class="primary" onClick={() => markSafe(true)}><ShieldCheck size={18} /> Отметить проверенным</button>}>
                <button onClick={() => markSafe(false)}>Снять отметку «Проверен»</button>
              </Show>
              <Show when={s().err}><p class="error">{s().err}</p></Show>
            </div>
          )}
        </Show>
      </div>
      <p class="section muted">{p.simple ? `Контакты · ${shown().length - 1}` : `Участники · ${shown().length}`}</p>
      <For each={shown()}>
        {(m) => (
          <div class="row person" classList={{ link: !m.me }} onClick={() => !m.me && p.onProfile(m.id)}>
            <Avatar id={m.id} dot onClick={m.me ? undefined : () => p.onProfile(m.id)} />
            <div class="grow">
              <b class="ellipsis">{nameOf(m.id)}{m.me ? " (вы)" : ""}</b>
              <div class="muted small" classList={{ online: m.online }} title={simple() ? undefined : m.id}>{m.me ? (simple() ? "в сети" : m.id) : presence(m)}<Show when={simple()}><Username id={m.id} me={m.me} /></Show><Show when={m.admin && !simple()}> · админ</Show>
                <Show when={status(m) === "ok"}> · проверен</Show></div>
              <Show when={status(m) === "changed"}><div class="error">Ключ сменился (новое устройство?) — проверьте код безопасности заново</div></Show>
            </div>
            <Show when={!m.me && amOwner() && !p.simple}>
              <button class="small" onClick={async (e) => {
                e.stopPropagation();
                try {
                  await invoke("set_admin", { id: m.id, on: !m.admin });
                } catch (x) {
                  setErr(errText(x));
                }
              }}>{m.admin ? "Снять админа" : "Сделать админом"}</button>
            </Show>
            <Show when={!m.me}>
              <button class="icon" onClick={(e) => (e.stopPropagation(), openSafe(m), e.currentTarget.closest(".scroll")?.scrollTo({ top: 0, behavior: motionEnabled() ? "smooth" : "auto" }))} title="Код безопасности">
                {status(m) === "changed" ? <ShieldAlert size={20} /> : <ShieldCheck size={20} />}
              </button>
              <button class="icon" disabled={p.inCall} onClick={(e) => (e.stopPropagation(), p.onCall(m.id, false))} title="Позвонить"><Phone size={20} /></button>
            </Show>
          </div>
        )}
      </For>
    </div>
  );
}

const dayKey = (ts: number) => new Date(ts).toDateString();
const dayLabel = (ts: number) => {
  const d = new Date(ts), now = new Date(), y = new Date();
  y.setDate(now.getDate() - 1);
  if (dayKey(ts) === now.toDateString()) return "Сегодня";
  if (dayKey(ts) === y.toDateString()) return "Вчера";
  return d.toLocaleDateString("ru", { day: "numeric", month: "long", year: d.getFullYear() === now.getFullYear() ? undefined : "numeric" });
};
// One bubble group: same sender, same day, within 10 minutes.
const same = (a?: Msg, b?: Msg) =>
  !!a && !!b && !a.call && !b.call && !a.service && !b.service && a.mine === b.mine && (a.mine || a.author === b.author)
  && dayKey(a.ts) === dayKey(b.ts) && Math.abs(b.ts - a.ts) < 600_000;
// The node writes «включил(а) …»; own lines read «Вы включили …».
const serviceText = (m: Msg) => (m.mine ? `Вы ${m.text.replace("ил(а)", "или")}` : `${authorName(m)} ${m.text}`);
const TTLS: [number, string][] = [[0, "Выкл"], [86_400, "1 день"], [604_800, "1 неделя"], [2_592_000, "1 месяц"]];
const plain = (m: Msg) => m.text || (m.media ? label(m.media) : "");
type Dialog = { kind: "delete" | "forward"; ids: string[] };
const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;
const isPhoto = (path: string) => /\.(jpe?g|png|webp)$/i.test(path);
const isVideo = (path: string) => /\.(mp4|m4v|webm|mov|mkv)$/i.test(path);

const linkPreview = () => localStorage.getItem("link_preview") !== "0";

function LinkCard(p: { l: NonNullable<Msg["link"]> }) {
  const [img, setImg] = createSignal("");
  createEffect(() => {
    const bytes = p.l.image;
    const url = bytes && bytes.length <= 24_576
      ? URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: "image/webp" })) : "";
    setImg(url);
    if (url) onCleanup(() => URL.revokeObjectURL(url));
  });
  return (
    <Show when={webLink(p.l.url)}>{(url) => (
    <a class="linkcard" href={url()} rel="noopener noreferrer" draggable={false}
      onClick={(e) => followWebLink(e, url())} onAuxClick={(e) => followWebLink(e, url())}>
      <Show when={img()}><img src={img()} alt="" /></Show>
      <div><small class="link-host">{new URL(url()).hostname}</small><b>{p.l.title}</b><span class="small">{p.l.desc}</span></div>
    </a>)}</Show>
  );
}

function Chat(p: {
  obscured: boolean; chat: string; title: string; readOnly: boolean; msgs: Msg[]; members: number; me: string; admin: boolean; peers: number; back: () => void; reload: () => Promise<void>;
  inCall: boolean; onCall: (video: boolean) => void; callErr: string; openChat: (id: string) => void; onJoin: (c: CallView) => void;
  muted: boolean; onMute: (on: boolean) => void; onProfile: () => void; onMention: (id: string) => void; onDelete: () => void;
  notificationTarget?: MessageNotification;
  onNotificationJumped: (target: MessageNotification) => void;
}) {
  const chatSpace = spaceId;
  const key = draftKey(p.chat);
  const [text, setText] = createSignal(getDraft(key));
  // Sent but not in the history yet (⏱); `real` is the event id once the node has it.
  const [pending, setPending] = createSignal<(Msg & { real?: string })[]>([]);
  const [reply, setReply] = createSignal<Msg>();
  const [editing, setEditing] = createSignal<Msg>();
  // «Отправить позже»: kept by the node, sent from Rust once due.
  type Later = { id: number; text: string; at: number };
  const [later, setLater] = createSignal<Later[]>([]);
  const [laterMenu, setLaterMenu] = createSignal(false), [laterList, setLaterList] = createSignal(false);
  const loadLater = () => invoke<Later[]>("scheduled", { chat: p.chat }).then(setLater, () => {});
  const fmtAt = (at: number) => new Date(at).toLocaleString([], { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  const laterPresets = (): [string, number][] => {
    const day = (h: number, d: number) => { const x = new Date(); x.setDate(x.getDate() + d); x.setHours(h, 0, 0, 0); return +x; };
    return [["Через час", Date.now() + 3600e3], ...(new Date().getHours() < 20 ? [["Сегодня вечером, 20:00", day(20, 0)] as [string, number]] : []), ["Завтра, 9:00", day(9, 1)]];
  };
  onMount(() => {
    let un: (() => void) | undefined, closed = false;
    const owner = spaceId;
    loadLater();
    listen<string>("scheduled-changed", (e) => {
      if (!closed && spaceId === owner && e.payload === owner) loadLater();
    }).then((u) => { if (closed) u(); else un = u; }, () => {});
    onCleanup(() => { closed = true; un?.(); });
  });
  let laterTimer = 0, laterHeld = false, customAt!: HTMLInputElement;
  const laterStart = () => {
    laterHeld = false;
    clearTimeout(laterTimer);
    laterTimer = window.setTimeout(() => (laterHeld = true, setLaterMenu(true)), 500);
  };
  const laterEnd = () => clearTimeout(laterTimer);
  const [menu, setMenu] = createSignal<{ m: Msg; x: number; y: number; url?: string }>();
  const [more, setMore] = createSignal(false); // the chat header's ⋮ menu
  const [menuShown, menuLeaving] = lingering(menu), [moreShown, moreLeaving] = lingering(more);
  const [ttl, setTtl] = createSignal(0), [ttlPick, setTtlPick] = createSignal(false); // «Автоудаление»
  // Disappearing messages go from the feed the moment they expire.
  const [clock, setClock] = createSignal(Date.now());
  const clockT = setInterval(() => p.msgs.some((m) => m.ttl) && setClock(Date.now()), 1000);
  onCleanup(() => clearInterval(clockT));
  const [sel, setSel] = createSignal<string[]>([]);
  const [dlg, setDlg] = createSignal<Dialog>();
  const [dlgShown, dlgLeaving] = lingering(dlg);
  const [atBottom, setAtBottom] = createSignal(true);
  const [fresh, setFresh] = createSignal(0);
  const [pinIx, setPinIx] = createSignal(0);
  const name = (id: string) => id === p.me ? "Вы" : memberOf(id)?.name || p.msgs.find((m) => m.author === id && m.authorName)?.authorName || (p.readOnly ? "Собеседник" : nameOf(id));
  const shown = () => {
    const ids = new Set(p.msgs.map((m) => m.id));
    const live = p.msgs.filter((m) => !m.ttl || m.ts + m.ttl * 1000 > clock());
    return [...live, ...pending().filter((x) => !x.real || !ids.has(x.real))];
  };
  // Bubbles: an album is one, shown at its first message.
  const grouped = createMemo(() => albums(shown()));
  // Only bubbles that arrive while the chat is open pop in: not the history on open, nor one re-rendered for a new status.
  const known = new Set<string>();
  let settled = false;
  createEffect(() => shown().length && requestAnimationFrame(() => (settled = true)));
  setTimeout(() => (settled = true), 1500); // an empty chat
  const itemsOf = (m: Msg) => grouped().items.get(m.id) ?? [m];
  // An album speaks (reply, copy, edit) through the message carrying its caption.
  const headOf = (m: Msg) => itemsOf(m).find((x) => x.text) ?? m;
  // Reactions of all an album's messages; a tap goes to the one already holding mine.
  const reactionsOf = (m: Msg) => {
    const all = new Map<string, { who: string[]; id: string }>();
    for (const x of itemsOf(m))
      for (const [e, who] of x.reactions) {
        const r = all.get(e) ?? { who: [], id: x.id };
        all.set(e, { who: [...new Set([...r.who, ...who])], id: who.includes(p.me) ? x.id : r.id });
      }
    return [...all];
  };
  createEffect(() => {
    const ids = new Set(p.msgs.map((m) => m.id));
    setPending((ps) => (ps.some((x) => x.real && ids.has(x.real)) ? ps.filter((x) => !x.real || !ids.has(x.real)) : ps));
  });
  let tmp = 0;
  // One send at a time: parallel invokes would reach the node (and get their order) in any order.
  let chain: Promise<unknown> = Promise.resolve();
  const queue = async (m: Partial<Msg>, run: () => Promise<string>, undo?: () => void) => {
    prepareSendSound();
    const id = `tmp-${++tmp}`;
    setPending((ps) => [...ps, { id, author: p.me, mine: true, text: "", ts: Date.now(), status: 0, media: null, call: null, reply: null, edited: false, pinned: false, reactions: [], ttl: 0, fwd: null, service: false, ...m }]);
    try {
      const job = chain.then(run);
      chain = job.catch(() => {});
      const real = await job;
      playSendSound();
      known.add(real);
      setPending((ps) => ps.map((x) => (x.id === id ? { ...x, real } : x)));
      setErr("");
      await p.reload();
    } catch (e) {
      setPending((ps) => ps.filter((x) => x.id !== id));
      setErr(errText(e));
      undo?.();
    }
  };
  const pinned = () => p.msgs.filter((m) => m.pinned);
  const pinShown = () => pinned()[pinIx() % Math.max(1, pinned().length)];
  const jump = (id: string) => {
    const el = list.querySelector(`[data-id~="${id}"]`);
    if (!el) return;
    el.scrollIntoView({ block: "center", behavior: motionEnabled() ? "smooth" : "auto" });
    el.classList.add("flash");
    setTimeout(() => el.classList.remove("flash"), 1600);
  };
  createEffect(() => {
    const target = p.notificationTarget;
    if (!target || !shown().some((m) => m.id === target.message)) return;
    const frame = requestAnimationFrame(() => {
      jump(target.message);
      p.onNotificationJumped(target);
    });
    onCleanup(() => cancelAnimationFrame(frame));
  });
  // Search in the loaded history; query undefined = closed. Starts at the newest match.
  const [query, setQuery] = createSignal<string>();
  const [cur, setCur] = createSignal("");
  const re = createMemo(() => {
    const q = query()?.trim();
    return q ? findRe(q) : undefined;
  });
  const hits = createMemo(() => {
    const r = re();
    return r ? p.msgs.filter((m) => !m.call && r.test(m.text)).map((m) => m.id) : [];
  });
  const hit = () => (hits().includes(cur()) ? cur() : hits().at(-1));
  const goHit = (d: number) => {
    const h = hits();
    if (!h.length) return;
    const id = h[(h.indexOf(hit()!) + d + h.length) % h.length];
    setCur(id);
    jump(id);
  };
  // Select whole albums. A range is bounded by the previous explicit pick,
  // not by the chronology in which the underlying items arrived.
  let anchor = "";
  const selectable = (m: Msg) => !m.id.startsWith("tmp-") && !m.call && !m.service;
  const toggle = (m: Msg, shift = false) => {
    if (!selectable(m)) return;
    const ids = itemsOf(m).map((x) => x.id);
    const current = new Set(sel());
    const range = grouped().list.filter(selectable);
    const a = range.findIndex((x) => x.id === anchor), b = range.findIndex((x) => x.id === m.id);
    if (shift && current.size && a >= 0 && b >= 0) {
      for (const x of range.slice(Math.min(a, b), Math.max(a, b) + 1))
        for (const item of itemsOf(x)) current.add(item.id);
    } else {
      const remove = current.has(m.id);
      for (const id of ids) remove ? current.delete(id) : current.add(id);
      anchor = m.id;
    }
    setSel([...current]);
  };
  const selected = createMemo(() => new Set(sel()));
  const picked = createMemo(() => sel().length ? shown().filter((m) => selected().has(m.id)) : []);
  createEffect(() => {
    // Expiry or remote deletion must not leave stale actions on screen.
    if (!sel().length && !menu() && !dlg()) return;
    const live = new Set(shown().map((m) => m.id));
    if (menu() && !live.has(menu()!.m.id)) setMenu(undefined);
    if (dlg()?.ids.some((id) => !live.has(id))) setDlg(undefined);
    if (sel().some((id) => !live.has(id))) setSel(sel().filter((id) => live.has(id)));
  });
  const copyText = async (text: string) => {
    if (!text) return false;
    try {
      await navigator.clipboard.writeText(text);
      toast("Скопировано");
      return true;
    } catch {
      toast("Нет доступа к буферу обмена");
      return false;
    }
  };
  const copy = (ms: Msg[]) => copyText(ms.map(plain).filter(Boolean).join("\n"));
  const copySelected = async () => {
    const selection = sel();
    if (await copy(picked()) && selection === sel()) setSel([]);
  };
  const act = (run: Promise<unknown>) => run.then(p.reload, (e) => setErr(errText(e)));
  const startEdit = (m: Msg) => {
    setReply(undefined);
    setEditing(m);
    setText(m.text);
    queueMicrotask(() => (grow(), input.focus()));
  };
  const startReply = (m: Msg) => {
    if (editing()) setText(getDraft(key));
    setEditing(undefined);
    setReply(m);
    input.focus();
  };
  const cancelCompose = () => {
    if (editing()) setText(getDraft(key));
    setEditing(undefined);
    setReply(undefined);
    queueMicrotask(grow);
  };
  // The gesture belongs to one pointer. Never turn scrolling, waveform
  // seeking, a held URL, or the release of a swipe into a second action.
  let pressTimer = 0, held = false, lastTouch = false, suppressUntil = 0;
  let touch: { x: number; y: number; pointer: number } | undefined;
  const [swipe, setSwipe] = createSignal<{ id: string; dx: number }>();
  const cancelPress = () => {
    clearTimeout(pressTimer);
    touch = undefined;
    setSwipe(undefined);
  };
  onCleanup(cancelPress);
  let menuFor: HTMLElement | undefined;
  const displayMenu = (m: Msg, x: number, y: number, target: Element) => {
    if (sel().length || !selectable(m)) return;
    menuFor = target.closest<HTMLElement>(".msg") ?? undefined;
    const href = target.closest<HTMLAnchorElement>("a.ext,a.linkcard")?.href;
    setMenu({ m, x, y, url: href && webLink(href) });
  };
  const press = (e: PointerEvent, m: Msg) => {
    cancelPress();
    held = false;
    suppressUntil = 0;
    lastTouch = e.pointerType === "touch";
    const target = e.target as Element;
    if (!lastTouch || !e.isPrimary || sel().length || !selectable(m) ||
        target.closest(".voice button,.wave,input,textarea,video,[role=slider]")) return;
    const { clientX: x, clientY: y, pointerId: pointer } = e;
    touch = { x, y, pointer };
    pressTimer = window.setTimeout(() => {
      if (!touch || touch.pointer !== pointer || !target.isConnected) return;
      held = true;
      cancelPress();
      vib(15);
      displayMenu(m, x, y, target);
    }, 420);
  };
  const swipeMove = (e: PointerEvent, m: Msg) => {
    if (!touch || touch.pointer !== e.pointerId) return;
    const dx = e.clientX - touch.x, dy = e.clientY - touch.y;
    if (!swipe() && Math.hypot(dx, dy) < 9) return;
    clearTimeout(pressTimer);
    suppressUntil = performance.now() + 750;
    if (p.readOnly || Math.abs(dy) >= Math.abs(dx) || dx > 0) return cancelPress();
    const d = Math.max(dx, -82);
    if ((swipe()?.dx ?? 0) > -56 && d <= -56) vib(15);
    setSwipe({ id: m.id, dx: d });
  };
  const unpress = (e: PointerEvent, m: Msg) => {
    if (held || swipe()) suppressUntil = performance.now() + 750;
    if (touch?.pointer !== e.pointerId) return;
    const reply = e.type === "pointerup" && swipe()?.id === m.id && swipe()!.dx <= -56;
    cancelPress();
    if (reply) startReply(headOf(m));
  };
  const openMenu = (e: MouseEvent, m: Msg) => {
    // Keep copy-by-mouse available for a native selection.
    if (!lastTouch && getSelection()?.toString()) return;
    e.preventDefault();
    if (lastTouch && (held || suppressUntil > performance.now() || (e.target as Element).closest(".wave,.voice button"))) return;
    if (lastTouch) {
      held = true;
      cancelPress();
    }
    displayMenu(m, e.clientX, e.clientY, e.target as Element);
  };
  const actionKey = (e: KeyboardEvent, m: Msg) => {
    if (e.currentTarget !== e.target || !selectable(m)) return;
    const el = e.currentTarget as HTMLElement;
    if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      const r = el.querySelector(".bubble")!.getBoundingClientRect();
      displayMenu(m, r.left + r.width / 2, r.top + r.height / 2, el);
    } else if (e.key === " " || (e.key === "Enter" && sel().length)) {
      if (!e.repeat) toggle(m, e.shiftKey);
    } else if (e.key === "Enter" && !p.readOnly) startReply(headOf(m));
    else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      const rows = [...list.querySelectorAll<HTMLElement>(".msg[tabindex]")];
      rows[rows.indexOf(el) + (e.key === "ArrowUp" ? -1 : 1)]?.focus();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };
  let tap = { id: "", at: 0 };
  const clickMsg = (e: MouseEvent, m: Msg) => {
    if (sel().length || e.shiftKey || e.metaKey || e.ctrlKey) {
      e.preventDefault();
      return toggle(m, e.shiftKey);
    }
    // Double taps react. Desktop double-click is native word selection.
    if (!lastTouch || p.readOnly || !selectable(m) ||
        (e.target as Element).closest("button,a,img:not(.sticker-img),video,.wave")) return;
    const double = tap.id === m.id && e.timeStamp - tap.at < 350;
    tap = { id: double ? "" : m.id, at: e.timeStamp };
    if (double) act(invoke("react", { id: headOf(m).id, emoji: "❤️" }));
  };
  const protectClick = (e: MouseEvent) => {
    const el = e.target as Element;
    if (!el.closest(".msg")) return;
    if (e.detail && (held || performance.now() < suppressUntil)) {
      e.stopImmediatePropagation();
      e.preventDefault();
      return;
    }
    // Capture first, including keyboard activation of a nested control.
    if (sel().length || e.shiftKey) {
      const id = el.closest<HTMLElement>(".msg")?.dataset.id?.split(" ")[0];
      const m = grouped().list.find((x) => x.id === id);
      if (m) {
        e.stopImmediatePropagation();
        e.preventDefault();
        toggle(m, e.shiftKey);
      }
    }
  };
  const [err, setErr] = createSignal("");
  // The message open in the full-screen viewer, and everything it can leaf through.
  const [view, setView] = createSignal("");
  const openView = (id: string) => !sel().length && setView(id);
  const shots = createMemo(() => p.msgs.filter((m) => m.media?.kind === "photo" || m.media?.kind === "video") as Shot[]);
  // Files waiting in the "send" window (like Telegram's): photos compressed unless unticked.
  const [toSend, setToSend] = createSignal<string[]>([]);
  const [attachAt, setAttachAt] = createSignal<{ x: number; y: number }>(); // the 📎 menu
  const [pollDlg, setPollDlg] = createSignal(false);
  const [caption, setCaption] = createSignal("");
  const [compress, setCompress] = createSignal(localStorage.getItem("compress") !== "0");
  const [drag, setDrag] = createSignal(false);
  const [video, setVideo] = createSignal(false);
  const [rec, setRec] = createSignal<Recording>();
  const [elapsed, setElapsed] = createSignal(0);
  const [slide, setSlide] = createSignal(0); // finger moved left while holding, px (≤ 0)
  const [lift, setLift] = createSignal(0); // finger moved up while holding, px (≥ 0)
  const [locked, setLocked] = createSignal(false); // recording locked: hands-free, send/cancel by buttons
  const [hint, setHint] = createSignal(""); // shown after a press too short to record
  const [arming, setArming] = createSignal(false);
  const [emo, setEmo] = createSignal<number>(); // open emoji panel: tab index, -1 = recent
  const [emoShown, emoLeaving] = lingering(emo);
  let composer!: HTMLDivElement;
  const keepInputFocus = (e: PointerEvent) => {
    if (e.button === 0 && document.activeElement === input) e.preventDefault();
  };
  createEffect(() => {
    if (emo() === undefined) return;
    const dismiss = (e: PointerEvent) => {
      if (e.target instanceof Node && !composer.contains(e.target)) setEmo(undefined);
    };
    document.addEventListener("pointerdown", dismiss, true);
    onCleanup(() => document.removeEventListener("pointerdown", dismiss, true));
  });
  const insertEmoji = (e: string) => {
    const a = input.selectionStart, b = input.selectionEnd, t = text();
    setText(t.slice(0, a) + e + t.slice(b));
    input.value = text();
    if (document.activeElement !== input) input.focus({ preventScroll: true });
    input.setSelectionRange(a + e.length, a + e.length);
    useEmoji(e);
    grow();
  };
  let preview!: HTMLVideoElement;
  // Android pickers give content:// URIs, not paths: read the files here and stash them for send_files.
  let picker!: HTMLInputElement;
  const pick = async () => {
    const files = [...(picker.files ?? [])];
    picker.value = "";
    const paths = await Promise.all(files.map(async (f) =>
      invoke<string>("stash", new Uint8Array(await f.arrayBuffer()), { headers: { name: encodeURIComponent(f.name) } })));
    sendFiles(paths);
  };

  const sendFiles = async (paths: string[]) => {
    if (!paths.length) return;
    await invoke("allow_preview", { paths }).catch(() => {});
    setCaption("");
    setToSend(paths);
  };
  const confirmSend = () => {
    const paths = toSend(), original = !compress(), text = caption();
    if (!paths.length) return;
    setToSend([]);
    queue({ text: paths.length > 1 ? `📎 Файлов: ${paths.length}` : `📎 ${baseName(paths[0])}` },
      () => invoke<string>("send_files", { space: chatSpace, chat: p.chat, paths, original, caption: text }),
      // Part of them may have gone out before the failure.
      () => void p.reload());
  };
  const attach = async (mediaOnly = false) => {
    prepareSendSound();
    try {
      if (android) {
        picker.accept = mediaOnly ? "image/*,video/*" : "";
        return picker.click();
      }
      const filters = mediaOnly ? [{ name: "Фото и видео", extensions: ["jpg", "jpeg", "png", "webp", "gif", "mp4", "mkv", "mov", "webm"] }] : undefined;
      const paths = await open({ multiple: true, filters });
      if (paths) await sendFiles(paths);
    } catch (e) { toast(errText(e)); }
  };
  onMount(() => {
    list.addEventListener("click", protectClick, true);
    // Media that loads later grows the list: keep the newest message in view.
    const bottom = () => atBottom() && (list.scrollTop = list.scrollHeight);
    list.addEventListener("load", bottom, true);
    list.addEventListener("loadedmetadata", bottom, true);
    // The reply bar or a growing input shrinks the list: keep the last message in view.
    // A restored draft (or a new text size) gets its height once the chat is visible (hidden on a phone until opened).
    let sized = 0;
    const fit = () => {
      if (list.clientHeight && sized !== msgSize()) (sized = msgSize()), grow();
    };
    const ro = new ResizeObserver(() => (fit(), bottom()));
    ro.observe(list);
    onCleanup(() => ro.disconnect());
    createEffect(() => (msgSize(), queueMicrotask(() => (fit(), bottom()))));
    const un = getCurrentWebview().onDragDropEvent((e) => {
      if (p.readOnly) return;
      if (e.payload.type === "drop") {
        setDrag(false);
        sendFiles(e.payload.paths);
      } else setDrag(e.payload.type !== "leave");
    });
    // Ctrl+V of a screenshot or copied files: the same as attaching them.
    const paste = async (e: ClipboardEvent) => {
      if (p.readOnly) return;
      const files = [...(e.clipboardData?.files ?? [])];
      if (!files.length) return;
      e.preventDefault();
      const paths = await Promise.all(files.map(async (f) =>
        invoke<string>("stash", new Uint8Array(await f.arrayBuffer()), { headers: { name: encodeURIComponent(f.name || "image.png") } })));
      sendFiles(paths);
    };
    document.addEventListener("paste", paste);
    const esc = (e: KeyboardEvent) => {
      if (view() || e.isComposing || e.defaultPrevented || !list.getClientRects().length) return;
      if ((e.ctrlKey || e.metaKey) && !menu() && !more() && !dlg() && !attachAt() && !toSend().length) {
        if (e.key.toLowerCase() === "f") {
          e.preventDefault();
          setQuery(query() ?? "");
          list.closest(".chat")?.querySelector<HTMLInputElement>(".searchbar input")?.select();
        } else if (e.key.toLowerCase() === "c" && sel().length && !getSelection()?.toString() &&
          !(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) {
          e.preventDefault();
          void copySelected();
        }
      }
      if (e.key !== "Escape") return;
      if (toSend().length) return setToSend([]);
      if (menu()) {
        setMenu(undefined);
        return menuFor?.focus({ preventScroll: true });
      }
      if (dlg()) return setDlg(undefined);
      if (more()) return setMore(false);
      if (attachAt()) {
        setAttachAt();
        return composer.querySelector<HTMLButtonElement>(".attach-trigger")?.focus();
      }
      if (pollDlg()) return setPollDlg(false);
      if (laterMenu() || laterList()) return (setLaterMenu(false), setLaterList(false));
      if (emo() !== undefined) return setEmo();
      if (rec()) return stopRec(false);
      if (sel().length) return setSel([]);
      if (query() !== undefined) return setQuery(undefined);
      cancelCompose();
    };
    addEventListener("keydown", esc);
    onCleanup(() => {
      void un.then((f) => f()).catch(() => {});
      list.removeEventListener("click", protectClick, true);
      list.removeEventListener("load", bottom, true);
      list.removeEventListener("loadedmetadata", bottom, true);
      document.removeEventListener("paste", paste);
      removeEventListener("keydown", esc);
    });
  });

  // 🎤/📹: a tap switches the mode, holding records; release sends, slide sideways (or Esc) cancels.
  // Hold: slide left past 120px cancels; slide up past 80px locks (release does nothing then; the big button sends).
  let holdTimer = 0, holdId = 0, hintTimer = 0, tick = 0, startX = 0, startY = 0, holding = false, red = false, raf = 0, halo!: HTMLElement;
  let changingRecorder = false;
  let ctx: AudioContext | undefined;
  // Telegram-like haptics: short ticks on start, entering the cancel zone, lock, send and cancel; never on every move.
  // The halo behind the mic scales 1.0–1.25 with the microphone's loudness (smoothed).
  const meter = (r: Recording) => {
    let lvl = 0;
    const show = (v: number) => {
      lvl += (v - lvl) * 0.25;
      if (halo) halo.style.transform = `scale(${1 + 0.25 * lvl})`;
    };
    if (r.level) {
      const poll = async () => {
        show(await r.level!());
        if (rec() === r) raf = requestAnimationFrame(() => void poll());
      };
      return void poll();
    }
    const stream = r.stream!;
    ctx = new AudioContext();
    const an = ctx.createAnalyser();
    an.fftSize = 512;
    ctx.createMediaStreamSource(stream).connect(an);
    const buf = new Uint8Array(an.fftSize);
    const frame = () => {
      an.getByteTimeDomainData(buf);
      let sum = 0;
      for (const v of buf) sum += (v - 128) ** 2;
      show(Math.min(1, Math.sqrt(sum / buf.length) / 128 * 4));
      raf = requestAnimationFrame(frame);
    };
    frame();
  };
  const stopRec = async (send: boolean) => {
    const r = rec();
    holding = false; // a release after the recording ended by itself does nothing
    clearTimeout(holdTimer);
    holdTimer = 0;
    setArming(false);
    clearInterval(tick);
    cancelAnimationFrame(raf);
    void ctx?.close();
    ctx = undefined;
    setRec(undefined);
    setSlide(0);
    setLift(0);
    setLocked(false);
    if (!r) return;
    const elapsed = Math.floor(performance.now() - r.started);
    const chat = p.chat;
    const kind = video() ? "videonote" : "voice";
    changingRecorder = true;
    let blob: Blob;
    try {
      if (!send || elapsed < 500) {
        if (!send) vib(50);
        await r.cancel();
        return;
      }
      prepareSendSound();
      blob = await r.stop();
    } catch (e) {
      setErr("Не удалось завершить запись: " + errText(e));
      return;
    } finally {
      changingRecorder = false;
    }
    if (!blob.size) return;
    const audio = kind === "voice" ? await analyzeVoice(blob) : undefined;
    const duration = audio?.duration ?? elapsed;
    if (duration < 500) return;
    vib(30); // after the mic closes: Android mutes haptics while audio is being recorded
    const body = new Uint8Array(await blob.arrayBuffer());
    const headers = { space: chatSpace, chat, kind, mime: r.mime, duration: String(duration), wave: (audio?.wave ?? []).join(",") };
    await queue({ text: kind === "voice" ? "🎤 Голосовое" : "📹 Видеосообщение" }, () => invoke<string>("send_rec", body, { headers }));
  };
  const down = (e: PointerEvent) => {
    e.preventDefault(); // no focus, text selection or closing keyboard: the press only records
    if (!e.isPrimary || e.button !== 0 || changingRecorder) return;
    // Locked: the big button is Send.
    if (locked()) return void stopRec(true);
    setEmo(undefined);
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    startX = e.clientX;
    startY = e.clientY;
    holding = true;
    setHint("");
    setArming(true);
    const id = ++holdId; // the mic may still be opening for an earlier press
    clearTimeout(holdTimer);
    const v = video();
    holdTimer = window.setTimeout(async () => {
      holdTimer = 0;
      changingRecorder = true;
      try {
        const r = await (android && !v ? recordNative().catch(() => record(false)) : record(v));
        if (!holding || id !== holdId) {
          await r.cancel();
          return;
        }
        vib(30); // the moment recording starts
        setRec(r);
        setElapsed(0);
        red = false;
        if (video()) preview.srcObject = r.stream ?? null;
        meter(r);
        tick = window.setInterval(() => {
          const elapsed = performance.now() - r.started;
          setElapsed(elapsed);
          if (!video()) invoke("typing", { chat: p.chat, voice: true }).catch(() => {});
          if (video() && elapsed >= 60_000) stopRec(true);
        }, 100);
      } catch (e) {
        if (holding) setErr("Нет доступа к микрофону или камере: " + errText(e));
      } finally {
        changingRecorder = false;
        setArming(false);
      }
    }, 200);
  };
  const up = () => {
    if (!holding) return; // already cancelled or locked while sliding
    // Released before recording was due: a tap, switches voice ↔ video.
    if (holdTimer) setVideo(!video());
    const r = rec();
    if (!r || performance.now() - r.started < 500) {
      setHint(`Удерживайте для записи ${video() ? "видео" : "голосового"}`);
      clearTimeout(hintTimer);
      hintTimer = window.setTimeout(() => setHint(""), 2000);
    }
    void stopRec(true); // sends; no recording or a too-short one is dropped
  };
  // The system took the pointer away (also fires after a normal release, when `holding` is already false).
  const abort = () => {
    if (holding) void stopRec(false);
  };
  onCleanup(() => (clearTimeout(hintTimer), void stopRec(false))); // leaving the chat frees the mic
  const move = (e: PointerEvent) => {
    if (!holding || !rec()) return;
    const dx = Math.min(0, e.clientX - startX), dy = Math.max(0, startY - e.clientY);
    if (dy > 80) {
      holding = false; // from now on the release is ignored
      setLocked(true);
      setSlide(0);
      setLift(0);
      vib(30);
    } else if (dx < -120) {
      holding = false;
      stopRec(false);
    } else {
      // One tick when the finger enters the cancel zone (the bar turns red), none while inside.
      const r = dx < -60;
      if (r !== red && (red = r)) vib(20);
      setSlide(dx);
      setLift(Math.min(dy, 80));
    }
  };
  let list!: HTMLDivElement;
  let input!: HTMLTextAreaElement;
  const ime = useComposerIme(android && !p.readOnly, () => input);
  const imeLabel = () => ime.visible() ? "Скрыть клавиатуру" : "Показать клавиатуру";
  // Stay at the bottom if already there (or on own send); otherwise count what came for the ↓ button.
  const near = () => list.scrollHeight - list.scrollTop - list.clientHeight < 80;
  const toBottom = (smooth = true) => list.scrollTo({ top: list.scrollHeight, behavior: smooth ? "smooth" : "instant" });
  let seen = -1;
  createEffect(() => {
    const all = shown();
    const added = seen < 0 ? 0 : Math.max(0, all.length - seen);
    const stick = seen < 0 || untrack(atBottom) || (added > 0 && all.at(-1)!.mine);
    seen = all.length;
    // Instant: a smooth scroll still running when the next message lands would read as "scrolled up".
    queueMicrotask(() => (stick ? toBottom(false) : setFresh((n) => n + added)));
  });
  createEffect(on(() => !!sel().length, () => {
    if (untrack(atBottom)) queueMicrotask(() => toBottom(false));
  }, { defer: true }));
  let hideDate = 0;
  onCleanup(() => clearTimeout(hideDate));
  const onScroll = () => {
    // While scrolling, only the newest sticky date is visible. The pinned
    // indicator fades at rest so it cannot cover a link or the waveform.
    const top = list.getBoundingClientRect().top;
    const days = list.querySelectorAll<HTMLElement>(".day");
    let stuck: HTMLElement | undefined;
    days.forEach((d, i) => {
      d.style.visibility = i + 1 < days.length && days[i + 1].offsetTop - d.offsetTop < d.offsetHeight ? "hidden" : "";
      d.classList.remove("at-rest");
      if (d.getBoundingClientRect().top <= top + 3) stuck = d;
    });
    clearTimeout(hideDate);
    if (stuck) hideDate = window.setTimeout(() => stuck?.classList.add("at-rest"), 1100);
    setAtBottom(near());
    if (near()) setFresh(0);
  };
  const grow = () => {
    if (!input?.isConnected) return;
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 160)}px`;
  };
  const send = () => {
    const t = text().trim();
    if (!t) return;
    setEmo(undefined);
    const ed = editing(), r = reply();
    setText(ed ? getDraft(key) : "");
    setEditing(undefined);
    setReply(undefined);
    queueMicrotask(grow);
    if (ed) return t !== ed.text && act(invoke("edit", { id: ed.id, text: t }));
    const mentions = p.chat ? [] : mentionIds(t, people());
    queue({ text: t, reply: r ? { id: r.id, author: r.author, text: plain(r) } : null },
      () => invoke<string>("send", { space: chatSpace, chat: p.chat, text: t, replyTo: r?.id ?? null, mentions, preview: linkPreview() }),
      // The chat may be closed by now: keep the unsent text as its draft unless a newer one exists.
      () => (getDraft(key) || setDraft(key, t), setText(t), setReply(r), queueMicrotask(grow)));
  };
  const sendLater = (at: number) => {
    const t = text().trim();
    if (!t || editing()) return;
    if (at <= Date.now()) return toast("Это время уже прошло");
    const r = reply();
    setLaterMenu(false);
    setEmo(undefined);
    setText("");
    setReply(undefined);
    queueMicrotask(grow);
    const mentions = p.chat ? [] : mentionIds(t, people());
    invoke("schedule_send", { chat: p.chat, text: t, replyTo: r?.id ?? null, mentions, at }).then(
      () => (loadLater(), toast(`Отправим ${fmtAt(at)}`)),
      (e) => (setText(t), setReply(r), toast(errText(e))));
  };
  // One tap sends; the typed text stays in the field.
  const sendSticker = (sticker: string, emoji: string) => {
    const r = reply();
    setEmo(undefined);
    setReply(undefined);
    queue({ text: emoji, sticker, reply: r ? { id: r.id, author: r.author, text: plain(r) } : null },
      () => invoke<string>("send", { space: chatSpace, chat: p.chat, text: emoji, replyTo: r?.id ?? null, sticker }),
      () => reply() || setReply(r));
  };
  const sendStickerFile = (path: string) => {
    setEmo(undefined);
    queue({ text: "Стикер" },
      () => invoke<string>("send_files", { space: chatSpace, chat: p.chat, paths: [path], original: false, caption: "", sticker: true }),
      () => void p.reload());
  };
  // The message being replied to is part of the draft: it survives closing the chat and a restart.
  const replyKey = `${key}:reply`;
  let replyWanted: string | null = null;
  try { replyWanted = localStorage.getItem(replyKey); } catch { /* not kept */ }
  createEffect(() => {
    if (!replyWanted) return;
    const m = p.msgs.find((x) => x.id === replyWanted);
    if (m) (replyWanted = null), !editing() && setReply(m);
  });
  createEffect(() => {
    const r = reply();
    if (!r && replyWanted) return; // not restored yet
    try { r ? localStorage.setItem(replyKey, r.id) : localStorage.removeItem(replyKey); } catch { /* not kept */ }
  });
  // While editing, the field holds the old message, not the draft.
  createEffect(() => {
    const t = text();
    if (!editing()) setDraft(key, t);
  });
  const mention = useMention({
    people: () => (p.chat ? [] : people()), text, input: () => input, avatar: (id) => <Avatar id={id} />,
    insert: (t, caret) => (setText(t), (input.value = t), input.focus(), input.setSelectionRange(caret, caret), grow()),
  });
  const canAll = (ids: string[]) => !p.readOnly && (p.admin || ids.every((id) => p.msgs.find((m) => m.id === id)?.mine));
  return (
    <section class="chat" inert={p.obscured} aria-label={p.title} classList={{ "has-selection": !!sel().length }}>
      <Show when={android && (!!menu() || !!sel().length)}>
        <BackLayer close={() => (setMenu(undefined), setSel([]))} />
      </Show>
      <Show when={android && !!more()}><BackLayer close={() => setMore(false)} /></Show>
      <Show when={android && !!attachAt()}><BackLayer close={() => setAttachAt()} /></Show>
      <Show when={android && !!dlg()}><BackLayer close={() => setDlg(undefined)} /></Show>
      <Show when={sel().length} fallback={<header class="bar">
        <button class="icon back" onClick={p.back} title="Назад"><ArrowLeft size={20} /></button>
        {p.chat ? <Avatar id={p.chat} dot={!p.readOnly} onClick={p.readOnly ? undefined : p.onProfile} /> : <div class="avatar group small-av"><Users size={18} /></div>}
        <div class="grow ellipsis" classList={{ link: !!p.chat && !p.readOnly }} onClick={() => p.chat && !p.readOnly && p.onProfile()}>
          <b>{p.title}</b>
          <div class="muted small ellipsis" classList={{ typing: !!typingText(p.chat), online: !!memberOf(p.chat)?.online }} title={p.chat ? linkText(memberOf(p.chat)) : ""}>
            {p.readOnly ? "История переписки" : typingText(p.chat) || (p.chat ? presence(memberOf(p.chat)) : `${p.members} участн.`)}
          </div>
        </div>
        <button class="icon desktop-only in-chat-search" title="Поиск в чате (Ctrl+F)"
          onClick={() => setQuery(query() === undefined ? "" : undefined)}><Search size={21} /></button>
        <Show when={!p.readOnly}><button class="icon" disabled={p.inCall || p.members < 2} onClick={() => p.onCall(false)}
          title={p.chat ? "Звонок" : "Групповой звонок"}><Phone size={20} /></button>
        </Show>
        <button class="icon" onClick={() => (setTtlPick(false), setMore(true), invoke<number>("timer", { chat: p.chat }).then(setTtl, () => {}))}
          title="Ещё"><EllipsisVertical size={20} /></button>
        <Show when={moreShown()}>
          <div class="overlay" classList={{ leaving: moreLeaving() }} onClick={() => setMore(false)}>
            <div class="menu more">
              <Show when={!ttlPick()} fallback={
                <For each={TTLS}>
                  {([secs, l]) => <button onClick={() => secs !== ttl() && act(invoke("set_timer", { chat: p.chat, secs }))}>
                    <Timer size={18} /> <span class="grow">{l}</span>{secs === ttl() && <Check size={16} />}</button>}
                </For>
              }>
              <button onClick={() => setQuery(query() === undefined ? "" : undefined)}><Search size={18} /> Поиск</button>
              <Show when={!p.readOnly}>
              <button disabled={p.inCall || p.members < 2} onClick={() => p.onCall(true)}><Video size={18} /> {p.chat ? "Видеозвонок" : "Групповой видеозвонок"}</button>
              <button onClick={() => p.onMute(!p.muted)}>{p.muted ? <><Bell size={18} /> Включить уведомления</> : <><BellOff size={18} /> Без звука</>}</button>
              <button onClick={(e) => (e.stopPropagation(), setTtlPick(true))}>
                <Timer size={18} /> <span class="grow">Автоудаление</span><span class="muted">{TTLS.find(([s]) => s === ttl())?.[1] ?? `${ttl()} с`}</span></button>
              <Show when={p.chat}>
                <button onClick={p.onProfile}><Users size={18} /> Профиль</button>
              </Show>
              <div class="muted small more-net"><NetDot n={p.peers} /><Show when={p.chat}><div>{linkText(memberOf(p.chat))}</div></Show></div>
              </Show>
              <Show when={p.chat}><button class="del" onClick={p.onDelete}><Trash2 size={18} /> Удалить чат</button></Show>
              </Show>
            </div>
          </div>
        </Show>
      </header>}>
        <header class="bar selbar" aria-label="Выбранные сообщения">
          <button class="icon" onClick={() => setSel([])} title="Отмена (Esc)" aria-label="Отменить выделение"><X size={22} /></button>
          <b class="grow" role="status" aria-live="polite">{sel().length}<span> выбрано</span></b>
          <Show when={!p.readOnly && picked().length === 1}>
            <button class="icon" aria-label="Ответить" title="Ответить"
              onClick={() => (startReply(picked()[0]), setSel([]))}><Reply size={21} /></button>
          </Show>
          <button class="icon" aria-label="Копировать" title="Копировать (Ctrl+C)" disabled={!picked().some(plain)}
            onClick={() => void copySelected()}><Copy size={20} /></button>
          <button class="icon" aria-label="Переслать" title="Переслать" disabled={picked().some((m) => !!m.poll)}
            onClick={() => setDlg({ kind: "forward", ids: picked().map((m) => m.id) })}><Forward size={22} /></button>
          <button class="icon del" aria-label="Удалить" title="Удалить"
            onClick={() => setDlg({ kind: "delete", ids: picked().map((m) => m.id) })}><Trash2 size={20} /></button>
        </header>
      </Show>
      <Show when={query() !== undefined}>
        <div class="searchbar">
          <input ref={(el) => queueMicrotask(() => el.focus())} placeholder="Поиск в чате" aria-label="Поиск в чате" value={query()}
            onInput={(e) => { setQuery(e.currentTarget.value); setCur(""); goHit(0); }}
            onKeyDown={(e) => e.key === "Enter" && !e.isComposing && goHit(e.shiftKey ? 1 : -1)} />
          <Show when={re()}>
            <small class="muted">{hits().length ? `${hits().indexOf(hit()!) + 1} из ${hits().length}` : "Не найдено"}</small>
          </Show>
          <button class="icon" disabled={!hits().length} onClick={() => goHit(-1)} title="Раньше (Enter)"><ChevronUp size={20} /></button>
          <button class="icon" disabled={!hits().length} onClick={() => goHit(1)} title="Позже (Shift+Enter)"><ChevronDown size={20} /></button>
          <button class="icon" onClick={() => setQuery(undefined)} title="Закрыть поиск (Esc)"><X size={20} /></button>
        </div>
      </Show>
      <Show when={pinShown()}>
        {(m) => (
          <div class="pinbar" onClick={() => (jump(m().id), setPinIx((i) => i + 1))} title="К сообщению">
            <Pin size={16} />
            <div class="grow">
              <b>Закреплённое{pinned().length > 1 ? ` · ${(pinIx() % pinned().length) + 1} из ${pinned().length}` : ""}</b>
              <div class="ellipsis small">{rich(plain(m()))}</div>
            </div>
            <button class="icon" title="Открепить" onClick={(e) => (e.stopPropagation(), act(invoke("pin", { id: m().id, pinned: false })))}><X size={16} /></button>
          </div>
        )}
      </Show>
      <div class="msgs-wrap">
        <div class="msgs" aria-label="Сообщения" role="region" ref={list} onScroll={onScroll} classList={{ selecting: !!sel().length }}>
          <Show when={!shown().length}><p class="empty muted">Здесь пока тихо. Напишите первым!</p></Show>
          <For each={grouped().list}>
            {(m, i) => {
              const prev = () => grouped().list[i() - 1], next = () => grouped().list[i() + 1];
              const items = () => itemsOf(m), head = () => headOf(m);
              const born = settled && !known.has(m.id);
              known.add(m.id);
              const status = () => Math.min(...items().map((x) => x.status));
              // 1–3 emoji and nothing else: large, without a bubble.
              const big = () => (items().length === 1 && !m.media && !m.reply && !m.fwd ? emojiOnly(head().text ?? "") : 0);
              return (
                <>
                  <Show when={!prev() || dayKey(prev()!.ts) !== dayKey(m.ts)}><div class="day"><span>{dayLabel(m.ts)}</span></div></Show>
                  {m.service ? <div class="call-line"><Timer size={14} />{serviceText(m)}</div> : m.call ? (
                    <div class="call-line" classList={{ missed: m.call.missed }}>
                      {m.call.missed ? <PhoneMissed size={14} /> : m.call.video ? <Video size={14} /> : <Phone size={14} />}
                      {m.mine || p.chat ? "" : `${authorName(m)} · `}{callLabel(m.call)} · {time(m.ts)}
                      <Show when={!p.readOnly && m.call.active && !p.inCall}><button class="link" onClick={() => p.onJoin(m.call!)}>Присоединиться</button></Show>
                    </div>
                  ) : (
                    <div class="msg" role="article" tabIndex={selectable(m) ? 0 : undefined}
                      aria-label={name(m.author) + ", " + time(m.ts) + (selected().has(m.id) ? ", выбрано" : "")}
                      aria-keyshortcuts="Shift+F10 Space" onKeyDown={(e) => actionKey(e, m)}
                      data-id={items().map((x) => x.id).join(" ")}
                      classList={{ born, mine: m.mine, cont: same(prev(), m), tail: !same(m, next()), sel: selected().has(m.id), found: items().some((x) => x.id === hit()),
                        // Photo/video alone: edge to edge with the time over it; a video note has no bubble at all.
                        bare: items().length === 1 && !!m.media && (m.media.kind === "photo" || m.media.kind === "video") && !m.text && !m.reply && !m.fwd && !m.reactions.length && !ownSticker(m),
                        note: m.media?.kind === "videonote" && !m.text && !m.reply, big: !!big() || !!m.sticker || ownSticker(m), sticker: !!m.sticker || ownSticker(m) }}
                      onClick={(e) => clickMsg(e, m)} onMouseDown={(e) => (e.shiftKey || !!sel().length) && e.preventDefault()} onContextMenu={(e) => openMenu(e, m)}
                      onPointerDown={(e) => press(e, m)} onPointerMove={(e) => swipeMove(e, m)} onPointerUp={(e) => unpress(e, m)} onPointerCancel={(e) => unpress(e, m)}
                      // Lifting the finger after a hold must not click the menu's backdrop and close it.
                      onTouchEnd={(e) => (held || performance.now() < suppressUntil) && e.cancelable && e.preventDefault()}
                      style={swipe()?.id === m.id ? { transform: `translateX(${swipe()!.dx}px)`, transition: "none" } : {}}>
                      <Show when={swipe()?.id === m.id}>
                        <span class="swipe-reply" style={{ opacity: Math.min(1, -swipe()!.dx / 60) }}><Reply size={18} /></span>
                      </Show>
                      <button class="pick" title="Выделить" aria-label="Выделить сообщение" aria-pressed={selected().has(m.id)}
                        onClick={(e) => (e.stopPropagation(), toggle(m, e.shiftKey))}>
                        <Show when={sel().includes(m.id)}><Check size={14} /></Show>
                      </button>
                      <Show when={!m.mine && !p.chat}>
                        <Show when={!same(m, next())} fallback={<div class="av-gap" />}>
                          <Avatar id={m.author} onClick={() => p.openChat(m.author)} />
                        </Show>
                      </Show>
                      <div class="bubble">
                        <Show when={!m.mine && !p.chat && !same(prev(), m)}>
                          <div class="author link" style={{ color: `hsl(${colorOf(m.author)} 50% 50%)` }} title="Написать лично"
                            onClick={(e) => (e.stopPropagation(), p.openChat(m.author))}>{authorName(m)}</div>
                        </Show>
                        <Show when={m.fwd}><div class="fwd">Переслано от <b>{m.fwd}</b></div></Show>
                        <Show when={m.reply}>
                          {(r) => (
                            <div class="quote" onClick={(e) => (e.stopPropagation(), jump(r().id))}>
                              <Show when={r().author}><b>{name(r().author)}</b></Show>
                              <span>{rich(r().text)}</span>
                            </div>
                          )}
                        </Show>
                        <Show when={items().length > 1} fallback={
                          <Show when={m.media}>
                            <MediaView id={m.id} m={m.media!} onView={() => openView(m.id)}
                              canReport={!m.mine && !p.readOnly && !m.id.startsWith("tmp-")}
                              played={m.mine && !p.readOnly ? m.voicePlayed : undefined} group={!p.chat} />
                          </Show>
                        }>
                          <Album items={items()} onView={openView} />
                        </Show>
                        <Show when={head().sticker}>{(id) => <Sticker id={id()} emoji={head().text} />}</Show>
                        <Show when={head().poll}>
                          {(q) => <PollCard id={head().id} text={head().text} poll={q()} author={m.mine} readOnly={p.readOnly} name={name} act={act} />}
                        </Show>
                        <Show when={!head().sticker && head().text && !head().poll}>
                          <span class="text" style={big() ? { "font-size": `${112 - 16 * big()}px` } : undefined}>
                            {re() ? richLinks(head().text, (t) => t.split(re()!).map((s, i) => i % 2 ? <mark>{rich(s)}</mark> : rich(s)))
                              : big() ? <LargeEmoji text={head().text} canReplay={() => !sel().length && !held} />
                              : p.chat ? richLinks(head().text) : mentionText(head().text, people(), p.onMention)}
                          </span>
                        </Show>
                        <Show when={head().link}>{(l) => <LinkCard l={l()} />}</Show>
                        <Show when={!p.readOnly && joinLink(head().text ?? "")}><JoinGroup text={head().text} mine={m.mine} /></Show>
                        <Show when={reactionsOf(m).length}>
                          <div class="reacts">
                            <For each={reactionsOf(m)}>
                              {([e, { who, id }]) => (
                                <button disabled={p.readOnly} classList={{ on: who.includes(p.me) }} title={who.map(name).join(", ")}
                                  onClick={(ev) => (ev.stopPropagation(), act(invoke("react", { id, emoji: e })))}>
                                  {rich(e)} {who.length}
                                </button>
                              )}
                            </For>
                          </div>
                        </Show>
                        <span class="meta">
                          <Show when={m.ttl}><span title="Автоудаление"><Timer size={11} /></span></Show>
                          <Show when={items().some((x) => x.pinned)}><Pin size={11} /></Show>
                          <Show when={items().some((x) => x.edited)}><span>изменено</span></Show>
                          {time(m.ts)}
                          <Show when={m.mine && !p.readOnly}>
                            <Switch>
                              <Match when={status() === 0 && now() - m.ts > 120_000}>
                                <span style={{ color: "#d33" }}>Не отправлено · <button class="link" style={{ color: "inherit", "text-decoration": "underline" }}
                                  onClick={(e) => (e.stopPropagation(), invoke("sync_now").then(() => toast("Пробуем отправить ещё раз"), (er) => toast(errText(er))))}>Повторить</button></span>
                              </Match>
                              <Match when={status() === 0}><span title="Отправляется"><Clock size={14} /></span></Match>
                              <Match when={status() === 1}><span title="Отправлено"><Check size={14} /></span></Match>
                              <Match when={status() === 2}><span title="Прочитано"><CheckCheck size={14} /></span></Match>
                            </Switch>
                          </Show>
                        </span>
                      </div>
                    </div>
                  )}
                </>
              );
            }}
          </For>
        </div>
        <Show when={!atBottom()}>
          <button class="down" onClick={() => (toBottom(), setFresh(0))} title="Вниз">
            <ChevronDown size={22} />
            <Show when={fresh()}><b class="badge">{fresh()}</b></Show>
          </button>
        </Show>
      </div>
      <Show when={menuShown()}>
        {(mn) => {
          const head = () => headOf(mn().m), ids = () => itemsOf(mn().m).map((x) => x.id);
          const pinnedOne = () => itemsOf(mn().m).find((x) => x.pinned);
          const [allEmo, setAllEmo] = createSignal(false);
          const react = (e: string) => (useEmoji(e), act(invoke("react", { id: head().id, emoji: e })));
          return (
          <div class="overlay message-overlay" classList={{ leaving: menuLeaving() }} onClick={() => setMenu(undefined)} onContextMenu={(e) => (e.preventDefault(), setMenu(undefined))}>
            <div class="menu message-menu" style={at(mn(), 284, 458)} role="dialog" aria-modal="true" aria-label="Действия сообщения"
              onKeyDown={menuKeys} ref={(el) => queueMicrotask(() => el.querySelector("button")?.focus({ preventScroll: true }))}>
              <div class="msg-preview" onClick={(e) => e.stopPropagation()}>
                <div><b>{name(head().author)}</b><small>{time(head().ts)}</small></div>
                <span>{rich((plain(head()) || "Сообщение").slice(0, 160))}</span>
              </div>
              <Show when={!p.readOnly}>
              <div class="emojis">
                <For each={["👍", "❤️", "😂", "😮", "😢", "🔥"]}>
                  {(e) => <button aria-label={"Реакция " + e} onClick={() => react(e)}><Emoji e={e} /></button>}
                </For>
                <button title="Все эмодзи" onClick={(e) => (e.stopPropagation(), setAllEmo(!allEmo()))}><Plus size={18} /></button>
              </div>
              <Show when={allEmo()}>
                <div class="emoji-grid react-grid">
                  <For each={[...new Set([...recentEmoji(), ...EMOJI.flatMap(([, l]) => l.split(" "))])]}>
                    {(e) => <button onClick={() => react(e)}><Emoji e={e} /></button>}
                  </For>
                </div>
              </Show>
              <Show when={reactionsOf(mn().m).length}>
                <div class="reactors">
                  <For each={reactionsOf(mn().m)}>{([e, { who }]) => <div><Emoji e={e} /> {who.map(name).join(", ")}</div>}</For>
                </div>
              </Show>
              <button onClick={() => startReply(head())}><Reply size={16} /> Ответить</button>
              <Show when={mn().m.mine && !head().sticker && !head().poll}><button onClick={() => startEdit(head())}><Pencil size={16} /> Редактировать</button></Show>
              <button onClick={() => act(invoke("pin", { id: (pinnedOne() ?? head()).id, pinned: !pinnedOne() }))}>
                {pinnedOne() ? <PinOff size={16} /> : <Pin size={16} />} {pinnedOne() ? "Открепить" : "Закрепить"}
              </button>
              </Show>
              <Show when={mn().url}>{(url) => <button onClick={() => void copyText(url())}><Link size={16} /> Копировать ссылку</button>}</Show>
              <Show when={plain(head())}><button onClick={() => copy([head()])}><Copy size={16} /> Копировать</button></Show>
              <Show when={head().media?.kind === "voice" || head().media?.kind === "videonote"}>
                <button onClick={() => invoke<string | null>("transcript", { id: head().id }).then((t) => (t ? navigator.clipboard.writeText(t).then(() => toast("Текст скопирован")) : toast("Текст ещё не расшифрован")), (e) => toast(errText(e)))}><Copy size={16} /> Копировать текст речи</button>
              </Show>
              <Show when={!head().poll}><button onClick={() => setDlg({ kind: "forward", ids: ids() })}><Forward size={16} /> Переслать</button></Show>
              <button onClick={() => { anchor = mn().m.id; setSel(ids()); menuFor?.focus({ preventScroll: true }); }}><CircleCheck size={16} /> Выделить</button>
              <button class="del" onClick={() => setDlg({ kind: "delete", ids: ids() })}><Trash2 size={16} /> Удалить</button>
            </div>
          </div>
          );
        }}
      </Show>
      <Show when={dlgShown()}>
        {(d) => (
          <div class="modal" classList={{ leaving: dlgLeaving() }} onClick={() => setDlg(undefined)}>
            <div class="card dialog" role="dialog" aria-modal="true" aria-label={d().kind === "delete" ? "Удалить сообщения" : "Переслать сообщения"}
              onClick={(e) => e.stopPropagation()} ref={(el) => queueMicrotask(() => el.querySelector<HTMLButtonElement>(":scope > button:last-child")?.focus())}>
              <Show when={d().kind === "delete"} fallback={
                <>
                  <h3>Переслать в чат</h3>
                  <ForwardList current={spaceId} avatar={(id) => <Avatar id={id} />}
                    people={people().filter((m) => !m.me && !m.removed).map((m) => ({ id: m.id, name: nameOf(m.id) }))}
                    onPick={(to, name, space) => {
                      const ids = d().ids;
                      setDlg(undefined);
                      setSel([]);
                      prepareSendSound();
                      if (!space) return act(invoke("forward", { ids, to }).then(playSendSound));
                      // Another space is opened for this: it takes a few seconds.
                      setHint(`Пересылаю в «${name}»…`);
                      act(invoke("forward_to_space", { ids, from: chatSpace, space, to }).then(() => { playSendSound(); setHint(`Переслано в «${name}»`); })
                        .finally(() => (clearTimeout(hintTimer), (hintTimer = window.setTimeout(() => setHint(""), 2000)))));
                    }} />
                </>
              }>
                <h3>{d().ids.length > 1 ? `Удалить ${d().ids.length} сообщ.?` : "Удалить сообщение?"}</h3>
                <button onClick={() => { const ids = d().ids; setDlg(undefined); setSel([]); act(invoke("delete", { ids, all: false })); }}>
                  Удалить у меня
                </button>
                <Show when={canAll(d().ids)}>
                  <button class="del" onClick={() => { const ids = d().ids; setDlg(undefined); setSel([]); act(invoke("delete", { ids, all: true })); }}>
                    Удалить у всех
                  </button>
                </Show>
              </Show>
              <button onClick={() => setDlg(undefined)}>Отмена</button>
            </div>
          </div>
        )}
      </Show>
      <Show when={err() || p.callErr}><p class="error pad-x">{err() || p.callErr}</p></Show>
      <Show when={toSend().length}>
        <div class="modal" onClick={() => setToSend([])}>
          <div class="card dialog" onClick={(e) => e.stopPropagation()}>
            <h3>{toSend().length > 1 ? `Отправить файлы: ${toSend().length}` : "Отправить файл"}</h3>
            <div class="send-previews">
              <For each={toSend()}>
                {(f) => isPhoto(f)
                  ? <img src={convertFileSrc(f)} alt="" />
                  : isVideo(f)
                  ? <video src={`${convertFileSrc(f)}#t=0.1`} preload="metadata" muted playsinline />
                  : <div class="file-chip"><Paperclip size={16} /> <span class="ellipsis">{baseName(f)}</span></div>}
              </For>
            </div>
            <Show when={toSend().some(isPhoto)}>
              <label class="check">
                <input type="checkbox" checked={compress()} onChange={(e) => {
                  setCompress(e.currentTarget.checked);
                  localStorage.setItem("compress", e.currentTarget.checked ? "1" : "0");
                }} />
                Сжать фото
              </label>
              <p class="muted small">{compress()
                ? "Отправится быстрее и займёт меньше места. Место съёмки и данные камеры будут удалены."
                : "Фото уйдёт файлом в исходном качестве, вместе с метаданными (место и время съёмки, камера)."}</p>
            </Show>
            <input placeholder="Подпись" aria-label="Подпись" value={caption()} onInput={(e) => setCaption(e.currentTarget.value)}
              onKeyDown={(e) => e.key === "Enter" && !e.isComposing && confirmSend()} />
            <button class="primary" onClick={confirmSend}><Send size={16} /> Отправить</button>
            <button onClick={() => setToSend([])}>Отмена</button>
          </div>
        </div>
      </Show>
      <Show when={drag()}><div class="drop">Отпустите, чтобы отправить</div></Show>
      <Show when={view()}><Viewer shots={shots()} at={view()} onAt={setView} onClose={() => setView("")} name={name} /></Show>
      <Show when={rec() && video()}><video ref={preview} class="circle live" autoplay muted playsinline /></Show>
      <Show when={editing() || reply()}>
        <div class="replybar">
          {editing() ? <Pencil size={18} /> : <Reply size={18} />}
          <div class="grow" onClick={() => jump((editing() ?? reply())!.id)}>
            <b>{editing() ? "Редактирование" : `Ответ: ${name(reply()!.author)}`}</b>
            <div class="ellipsis small">{rich(plain((editing() ?? reply())!))}</div>
          </div>
          <button class="icon" onClick={cancelCompose} title="Отмена (Esc)"><X size={18} /></button>
        </div>
      </Show>
      <Show when={later().length}>
        <div class="laterbar">
          <div class="row" onClick={() => setLaterList(!laterList())}>
            <Clock size={16} /> <span class="grow">Отложено: {later().length}</span>
            {laterList() ? <ChevronDown size={16} /> : <ChevronUp size={16} />}
          </div>
          <Show when={laterList()}>
            <For each={later()}>
              {(l) => (
                <div class="row item">
                  <span class="when">{fmtAt(l.at)}</span>
                  <span class="grow ellipsis small">{l.text}</span>
                  <button onClick={() => invoke("send_scheduled_now", { id: l.id }).then(loadLater, (e) => toast(errText(e)))}>Сейчас</button>
                  <button class="icon" title="Отменить" onClick={() => invoke("cancel_scheduled", { id: l.id }).then(loadLater, (e) => toast(errText(e)))}><X size={16} /></button>
                </div>
              )}
            </For>
          </Show>
        </div>
      </Show>
      <Show when={laterMenu()}>
        <div class="overlay" onClick={() => setLaterMenu(false)} onContextMenu={(e) => (e.preventDefault(), setLaterMenu(false))}>
          <div class="menu later-menu" onClick={(e) => e.stopPropagation()}>
            <b class="head">Отправить позже</b>
            <For each={laterPresets()}>{([label, at]) => <button onClick={() => sendLater(at)}><Clock size={16} /> {label}</button>}</For>
            <div class="custom">
              <input type="datetime-local" ref={(el) => (customAt = el)} />
              <button class="primary" onClick={() => customAt.value ? sendLater(new Date(customAt.value).getTime()) : toast("Выберите дату и время")}>Своё время</button>
            </div>
          </div>
        </div>
      </Show>
      <Show when={!p.readOnly}>
      <input ref={picker} type="file" multiple hidden onChange={() => void pick().catch((e) => toast(errText(e)))} />
      <div ref={composer} class="composer">
        <button class="icon attach-trigger" aria-label="Прикрепить" title="Прикрепить файл (или перетащите в окно)"
          aria-expanded={!!attachAt()} onClick={(e) => {
            const rect = e.currentTarget.getBoundingClientRect();
            setAttachAt({ x: rect.left, y: rect.top - 168 });
          }}><Paperclip size={23} /></button>
        <Show when={attachAt()}>
          {(pt) => (
            <div class="overlay attach-overlay" onClick={() => setAttachAt()}>
              <div class="menu attach-menu" style={at(pt(), 246, 166)} role="dialog" aria-label="Вложения" onKeyDown={menuKeys}
                ref={(el) => queueMicrotask(() => el.querySelector("button")?.focus({ preventScroll: true }))}>
                <button onClick={() => void attach(true)}><span><ImageIcon size={19} /></span> Фото и видео</button>
                <button onClick={() => void attach()}><span><FileIcon size={19} /></span> Файл</button>
                <button onClick={() => setPollDlg(true)}><span><ChartBar size={19} /></span> Создать опрос</button>
              </div>
            </div>
          )}
        </Show>
        <Show when={pollDlg()}>
          <PollDialog onClose={() => setPollDlg(false)} onSend={(question, options, multi, anonymous) =>
            (setPollDlg(false), act(invoke("send_poll", { chat: p.chat, question, options, multi, anonymous })))} />
        </Show>
        <Show when={rec() && !locked()}>
          <div class="lock-tip" style={{ transform: `translate(${slide()}px, ${-lift()}px)` }}><LockIcon size={18} /><ChevronUp size={16} /></div>
        </Show>
        <Show when={hint()}><div class="rec-hint" role="status">{hint()}</div></Show>
        {/* While recording the field stays in place (hidden): the bar keeps its height. */}
        <div class="field-wrap" classList={{ rec: !!rec() }}>
          <Show when={rec()}>
            <div class="recording" classList={{ cancel: slide() < -60 }}>
              <i class="dot" /> {Math.floor(elapsed() / 60000)}:{String(Math.floor(elapsed() / 1000) % 60).padStart(2, "0")},{Math.floor(elapsed() / 100) % 10}
              <Show when={locked()} fallback={
                <span class="muted small grow" style={{ opacity: 1 - Math.min(1, -slide() / 120) }}>‹ Влево — отмена</span>
              }>
                <span class="grow" />
                <button class="link" onClick={() => stopRec(false)}>Отмена</button>
              </Show>
            </div>
          </Show>
          <button class="icon emoji-toggle" classList={{ on: emo() !== undefined }} title="Смайлики" aria-expanded={emo() !== undefined}
            onPointerDown={keepInputFocus}
            onClick={() => setEmo(emo() !== undefined ? undefined : recentEmoji().length ? -1 : 0)}><Smile size={22} /></button>
        <textarea ref={input} rows={1} aria-label="Сообщение" placeholder={video() ? "Сообщение · удерживайте 📹 для видеосообщения" : "Сообщение"} value={text()}
          onInput={(e) => {
            setText(e.currentTarget.value);
            mention.track(e);
            grow();
            // The core sends at most once per 3 s.
            if (text().trim() && !editing()) invoke("typing", { chat: p.chat, voice: false }).catch(() => {});
          }}
          onClick={(e) => { ime.tapField(); mention.track(e); }} onKeyUp={mention.track}
          onKeyDown={(e) => {
            if (mention.key(e)) return;
            if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
              e.preventDefault();
              send();
            }
          }} />
          <Show when={android && !rec()}>
            <button type="button" class="icon ime-toggle" title={imeLabel()} aria-label={imeLabel()}
              aria-pressed={ime.visible()} onPointerDown={keepInputFocus}
              onClick={() => { setEmo(undefined); ime.toggle(); }}>
              <Show when={ime.visible()} fallback={<KeyboardIcon size={21} aria-hidden="true" />}>
                <KeyboardOff size={21} aria-hidden="true" />
              </Show>
            </button>
          </Show>
        </div>
        {mention.view()}
        <Show when={emoShown() !== undefined}>
          <div class="emoji-panel card" classList={{ leaving: emoLeaving() }} onPointerDown={(e) => {
            if (e.target instanceof Element && e.target.closest("button")) keepInputFocus(e);
          }}>
            <Picker send={sendSticker} sendFile={sendStickerFile} error={(e) => toast(errText(e))}>
              <div class="emoji-tabs">
                <Show when={recentEmoji().length}>
                  <button classList={{ active: emoShown() === -1 }} onClick={() => setEmo(-1)} title="Недавние"><Clock size={18} /></button>
                </Show>
                <For each={EMOJI}>{([icon], i) => <button classList={{ active: emoShown() === i() }} onClick={() => setEmo(i())}><Emoji e={icon} /></button>}</For>
              </div>
              <div class="emoji-grid">
                <For each={emoShown() === -1 ? recentEmoji() : EMOJI[emoShown()!][1].split(" ")}>
                  {(e) => <button onClick={() => insertEmoji(e)}><Emoji e={e} /></button>}
                </For>
              </div>
            </Picker>
          </div>
        </Show>
        <Show when={!rec() && (text().trim() || editing())} fallback={
          <button class="icon mic" classList={{ live: !!rec(), arming: arming() && !rec() }}
            style={rec() ? { transform: `translateX(${slide()}px)` } : undefined}
            onPointerDown={down} onPointerUp={up} onPointerMove={move} onPointerCancel={abort} onLostPointerCapture={(e) => e.target === e.currentTarget && abort()}
            onContextMenu={(e) => e.preventDefault()}
            title={video() ? "Удерживайте — видеосообщение; нажмите — голосовое" : "Удерживайте — голосовое; нажмите — видеосообщение"}>
            <i class="halo" ref={halo} />
            {locked() ? <Send size={22} /> : video() ? <Video size={22} /> : <Mic size={22} />}
          </button>
        }>
          <button class="icon send" disabled={!text().trim()} onPointerDown={(e) => (keepInputFocus(e), editing() || laterStart())} onPointerUp={laterEnd} onPointerLeave={laterEnd} onPointerCancel={laterEnd}
            onClick={() => (laterHeld ? (laterHeld = false) : send())} onContextMenu={(e) => (e.preventDefault(), editing() || !text().trim() || setLaterMenu(true))}
            title={editing() ? "Сохранить" : "Отправить (удерживайте — отправить позже)"}>
            {editing() ? <Check size={22} /> : <Send size={22} />}
          </button>
        </Show>
      </div>
      </Show>
    </section>
  );
}

function Calls(p: { calls: CallView[]; onCall: (video: boolean, to: string) => void; onJoin: (call: CallView) => void; inCall: boolean }) {
  return (
    <div class="scroll">
      <Show when={!p.calls.length}><p class="empty muted">Звонков пока не было</p></Show>
      <For each={p.calls}>
        {(c) => {
          // Who the call was with: the partner of a 1:1 chat, else the offerer (group call).
          const who = () => c.chat || c.author;
          return (
            <div class="row">
              {c.chat || !c.mine ? <Avatar id={who()} /> : <div class="avatar group"><Hash size={20} /></div>}
              <div class="grow">
                <b class="ellipsis">{c.chat ? nameOf(c.chat) : c.mine ? groupName() : `${nameOf(c.author)} · ${groupName()}`}</b>
                <div class="muted small ellipsis" classList={{ error: !c.active && c.missed && !c.mine }}>
                  {c.mine ? "↗ " : "↙ "}{callLabel(c)} · {when(c.ts) === time(c.ts) ? time(c.ts) : `${when(c.ts)}, ${time(c.ts)}`}
                </div>
              </div>
              <button class="icon" disabled={p.inCall} onClick={() => c.active ? p.onJoin(c) : p.onCall(c.video, c.chat)} title={c.active ? "Присоединиться" : "Позвонить снова"}>
                {c.video ? <Video size={20} /> : <Phone size={20} />}
              </button>
            </div>
          );
        }}
      </For>
    </div>
  );
}

function Incoming(p: { c: CallSignal; account?: string; onAccept: () => void; onReject: () => void }) {
  onCleanup(ring("in"));
  return (
    <div class="call-screen incoming">
      <Avatar id={p.c.author} />
      <h2>{p.c.name}</h2>
      <p class="muted">{p.c.video ? "Входящий видеозвонок" : "Входящий звонок"}{p.account && ` · ${p.account}`}</p>
      <div class="call-buttons">
        <button class="round hang" onClick={p.onReject} title="Отклонить"><PhoneOff size={26} /></button>
        <button class="round accept" onClick={p.onAccept} title="Принять">{p.c.video ? <Video size={26} /> : <Phone size={26} />}</button>
      </div>
    </div>
  );
}

/** Mounted while the call is full screen: Back (and the arrow) folds it into the bar. */
function CallTop(p: { onMini: () => void; label: string }) {
  const close = useBack(() => p.onMini());
  return (
    <div class="call-top">
      <button class="icon" onClick={close} title="Свернуть"><ChevronDown size={26} /></button>
      <span class="muted">{p.label}</span>
    </div>
  );
}

function CallScreen(p: { a: Active; space: string; waitingMs?: number; tiles: Peer[]; media: CallMedia; onEnd: () => void }) {
  const [mini, setMini] = createSignal(false);
  const [now, setNow] = createSignal(Date.now());
  const [mic, setMic] = createSignal(p.media.mic);
  const [cam, setCam] = createSignal(p.media.cam);
  const [gear, setGear] = createSignal(false);
  const [camErr, setCamErr] = createSignal(p.media.camErr);
  const [front, setFront] = createSignal(true);
  const [screen, setScreen] = createSignal(p.media.screen);
  const [waitingAt, setWaitingAt] = createSignal(Date.now());
  const [adding, setAdding] = createSignal(false);
  const [invites, setInvites] = createSignal<Record<string, { until: number; rejected?: boolean }>>({});
  const [addErr, setAddErr] = createSignal("");
  p.media.onScreenEnd = () => setScreen(false);
  const toggleScreen = async () => {
    setCamErr("");
    try {
      await p.media.setScreen(!screen());
      setScreen(!screen());
    } catch (e) {
      // Closing the picker is not an error.
      if ((e as Error)?.name !== "NotAllowedError") setCamErr(`Демонстрация экрана: ${e}`);
    }
  };
  const invite = async (id: string) => {
    if (pendingInvite(id)) return;
    setAddErr("");
    setInvites((old) => ({ ...old, [id]: { until: Date.now() + CALL_WAIT_MS } }));
    try {
      await invoke("call_invite", { chat: id });
    } catch (e) {
      setInvites((old) => {
        const next = { ...old };
        delete next[id];
        return next;
      });
      setAddErr(errText(e));
    }
  };
  const rejectedInvite = createMemo(() => p.a.rejectedInvite);
  createEffect(() => {
    const account = rejectedInvite()?.author;
    if (account) setInvites((old) => old[account] ? { ...old, [account]: { until: 0, rejected: true } } : old);
  });
  const t = setInterval(() => setNow(Date.now()), 250);
  onCleanup(() => clearInterval(t));
  createEffect(() => {
    p.waitingMs;
    setWaitingAt(Date.now());
  });
  // Ringback until someone answers.
  createEffect(() => {
    if (!p.a.started) onCleanup(ring("out"));
  });
  const toggleMic = () => (p.media.setMic(!mic()), setMic(!mic()));
  const waiting = () => p.waitingMs === undefined ? "" : ` · ${clock(Math.max(0, p.waitingMs - (now() - waitingAt())))}`;
  const dur = () => p.waitingMs !== undefined
    ? `${p.a.started ? "Ожидаем участников" : "Ждём ответа"}${waiting()}`
    : p.a.started ? clock(now() - p.a.started) : "Ждём ответа";
  const participantIds = () => new Set([
    ...p.a.peers,
    ...p.tiles.map((t) => t.account() ?? t.id),
  ]);
  const candidates = () => {
    if (p.space !== p.a.space) return [];
    const active = participantIds();
    const seen = new Set<string>();
    return people().filter((m) => {
      if (m.me || m.removed || m.id === p.a.chat || active.has(m.id) || seen.has(m.id)) return false;
      seen.add(m.id);
      return true;
    });
  };
  const pendingInvite = (id: string) => (invites()[id]?.until ?? 0) > now()
    && !participantIds().has(id);
  const toggleCam = async () => {
    setCamErr("");
    try {
      await p.media.setCam(!cam());
      setCam(!cam());
    } catch (e) {
      setCamErr(camError(e));
    }
  };
  const flip = async () => {
    setCamErr("");
    await p.media.flipCam().catch((e) => setCamErr(camError(e)));
    setFront(p.media.facing === "user");
  };
  return (
    <Show when={!mini()} fallback={
      <div class="callbar">
        <button class="icon" onClick={toggleMic} title={mic() ? "Выключить микрофон" : "Включить микрофон"}>{mic() ? <Mic size={20} /> : <MicOff size={20} />}</button>
        <button class="callbar-info" onClick={() => (setGear(false), setMini(false))} title="Развернуть звонок">
          <b class="ellipsis">{p.a.chat ? nameOf(p.a.chat) : `${groupName()} · ${p.tiles.length + 1}`}</b>
          <span>{dur()}</span>
        </button>
        <button class="icon hang" onClick={p.onEnd} title="Завершить"><PhoneOff size={20} /></button>
      </div>
    }>
    <div class="call-screen">
      <CallTop onMini={() => setMini(true)} label={dur()} />
      <div class="call-grid">
        <For each={p.tiles}>
          {(t) => (
            <div class="tile" classList={{ talking: now() - t.talkAt < 400 }}>
              {/* Video shows while frames come; otherwise the avatar. */}
              <div style={{ display: now() - t.videoAt < 1500 ? "contents" : "none" }}>{t.canvas}</div>
              <Show when={now() - t.videoAt >= 1500}><Avatar id={t.id} /></Show>
              <span class="tile-name">{nameOf(t.id)} <Signal net={t.net()} /></span>
            </div>
          )}
        </For>
        <Show when={!p.tiles.length}>
          <div class="tile"><span class="muted">{p.a.started ? "Ожидаем участников…" : "Ждём ответа"}</span></div>
        </Show>
      </div>
      <Show when={cam() || screen()}>
        <video class="self" classList={{ back: !front() }} autoplay muted playsinline ref={(v) => (v.srcObject = p.media.local)} />
      </Show>
      <Show when={camErr()} fallback={
        <Show when={p.media.weak() && (cam() || screen())}><p class="call-err weak">Слабая сеть: ваше видео на паузе, идёт только звук</p></Show>
      }><p class="error call-err">{camErr()}</p></Show>
      <div class="call-buttons">
        <button class="round" classList={{ off: !mic() }} onClick={toggleMic}
          title={mic() ? "Выключить микрофон" : "Включить микрофон"}>{mic() ? <Mic size={24} /> : <MicOff size={24} />}</button>
        <button class="round" classList={{ off: !cam() }} onClick={toggleCam}
          title={cam() ? "Выключить камеру" : "Включить камеру"}>{cam() ? <Video size={24} /> : <VideoOff size={24} />}</button>
        <Show when={android && cam()}><button class="round" onClick={flip} title="Сменить камеру"><SwitchCamera size={24} /></button></Show>
        <Show when={!android}>
          <button class="round" classList={{ off: screen() }} onClick={toggleScreen}
            title={screen() ? "Остановить демонстрацию" : "Демонстрация экрана или окна"}>{screen() ? <ScreenShareOff size={24} /> : <ScreenShare size={24} />}</button>
        </Show>
        <button class="round" onClick={() => (setAddErr(""), setAdding(true))} title="Добавить в звонок"><UserPlus size={24} /></button>
        <button class="round" classList={{ off: gear() }} onClick={() => setGear(!gear())} title="Голос и видео"><Settings size={24} /></button>
        <button class="round hang" onClick={p.onEnd} title="Завершить"><PhoneOff size={24} /></button>
      </div>
      <Show when={gear()}>
        <div class="call-settings scroll pad"><VoiceSettings /></div>
      </Show>
      <Show when={adding()}>
        <div class="modal" onClick={() => setAdding(false)}>
          <div class="card dialog" onClick={(e) => e.stopPropagation()}>
            <h3>Добавить в звонок</h3>
            <div class="dialog-list">
              <For each={candidates()} fallback={<p class="muted">{p.space === p.a.space ? "Некого добавить" : "Откройте аккаунт этого звонка"}</p>}>
                {(m) => (
                  <button class="call-invite-row" disabled={pendingInvite(m.id)} onClick={() => invite(m.id)}>
                    <Avatar id={m.id} /><b class="call-invite-name ellipsis">{nameOf(m.id)}</b>
                    <Show when={invites()[m.id]}>
                      <span class="call-invite-status muted">{pendingInvite(m.id) ? "Звоним…" : invites()[m.id]?.rejected ? "Отклонён" : "Без ответа"}</span>
                    </Show>
                  </button>
                )}
              </For>
            </div>
            <Show when={addErr()}><p class="error">{addErr()}</p></Show>
            <button onClick={() => setAdding(false)}>Готово</button>
          </div>
        </div>
      </Show>
    </div>
    </Show>
  );
}
