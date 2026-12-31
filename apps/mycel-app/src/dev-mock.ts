// Browser-only fake backend for UI work (`npm run dev` without Tauri). Never runs in the app or the build.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { waveBlob } from "./voice-audio";

if (import.meta.env.DEV && !(window as any).__TAURI_INTERNALS__) {
  mockWindows("main");
  (window as any).__TAURI_INTERNALS__.convertFileSrc = (p: string) => p;
  localStorage.setItem("mode", localStorage.getItem("mode") ?? "simple");
  const now = Date.now(), min = 60_000, day = 86_400_000;
  const ME = "aa11", ANNA = "b2c4", OLEG = "3f90", MAMA = "c7d1", WORK = "e512";
  const photo = "data:image/svg+xml," + encodeURIComponent(
    `<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300"><defs><linearGradient id="g" x2="1" y2="1"><stop stop-color="#5b8bd9"/><stop offset="1" stop-color="#e8a33d"/></linearGradient></defs><rect width="400" height="300" fill="url(#g)"/><circle cx="300" cy="80" r="40" fill="#fff8"/><path d="M0 300 L120 160 L220 260 L290 200 L400 300Z" fill="#2a3b2a"/></svg>`);
  const wave = Array.from({ length: 48 }, (_, i) => Math.round(60 + 160 * Math.abs(Math.sin(i * 0.7))));
  // A quiet, synthetic local clip makes the actual player / slider testable in the browser.
  const hz = 16000;
  const audio = waveBlob(Float32Array.from({ length: 14 * hz }, (_, i) =>
    0.035 * Math.sin(2 * Math.PI * i * 300 / hz) * Math.sin(Math.PI * i / (hz / 2)) ** 2), hz);
  const voice = { wave, duration_ms: 14_000, path: URL.createObjectURL(audio), mime: "audio/wav", size: audio.size };
  const members = [
    { id: ME, me: true, admin: true, owner: true, name: "Евгений", avatar: "", color: 0, link: null, online: false, seen: null, hidden: false },
    { id: ANNA, me: false, admin: false, owner: false, name: "Анна Смирнова", avatar: "", color: 6, link: "direct", online: true, seen: now, hidden: false },
    { id: OLEG, me: false, admin: false, owner: false, name: "Олег", avatar: "", color: 4, link: null, online: false, seen: now - 25 * min, hidden: false },
    { id: MAMA, me: false, admin: false, owner: false, name: "Мама", avatar: "", color: 7, link: "relay", online: false, seen: now, hidden: true },
    { id: WORK, me: false, admin: false, owner: false, name: "Константин Константинопольский", avatar: "", color: 2, link: null, online: false, seen: now - 3 * day, hidden: false },
  ];
  let n = 0;
  const m = (author: string, text: string, ts: number, extra: any = {}) => ({
    id: `m${++n}`, author, mine: author === ME, text, ts, status: author === ME ? 2 : 0, media: null, call: null, reply: null,
    edited: false, pinned: false, reactions: [], ttl: 0, fwd: null, service: false, ...extra,
  });
  const media = (kind: string, more: any) => ({ kind, name: null, mime: "", size: 120_000, blurhash: null, wave: null, duration_ms: null, dims: null, path: null, ...more });
  const hist: Record<string, any[]> = {
    [ANNA]: [
      m(ANNA, "Привет! Как съездил?", now - day - 60 * min),
      m(ME, "Отлично, вот фото с горы", now - day - 55 * min),
      m(ME, "", now - day - 54 * min, { media: media("photo", { dims: [4, 3], path: photo }) }),
      m(ANNA, "Вау, красота 😍", now - day - 50 * min, { reactions: [["❤️", [ME]]] }),
      m(ANNA, "", now - 40 * min, { media: media("voice", voice) }),
      m(ME, "", now - 39 * min, { media: media("voice", voice), voicePlayed: true }),
      m(ME, "", now - 38 * min, { media: media("voice", voice), voicePlayed: false }),
      m(ME, "Да, давай в субботу. Я возьму палатку и горелку, с тебя карта и что-нибудь поесть на два дня", now - 30 * min, { reply: { id: "m4", author: ANNA, text: "Вау, красота 😍" } }),
      m(ANNA, "Договорились!", now - 12 * min),
      m(ANNA, "Во сколько выезжаем?", now - 11 * min),
      m(ANNA, "🐱", now - 10 * min, { sticker: "f3d/1f431" }),
      m(ANNA, "🦖", now - 9 * min, { sticker: "other/1f996" }),
      m(ME, "В 8 у метро", now - 5 * min, { status: 1, edited: true }),
    ],
    [OLEG]: [m(OLEG, "Скинь, пожалуйста, документы по проекту", now - 2 * 60 * min), m(ME, "Держи", now - 100 * min, { media: media("file", { name: "Отчёт за квартал (финальная версия).pdf", size: 2_400_000, path: "x" }) })],
    [MAMA]: [m(MAMA, "Ты поел?", now - 3 * min), m(MAMA, "Позвони, как будет время", now - 2 * min)],
    [WORK]: [m(WORK, "Созвон перенесли на четверг, в 15:00 по Москве, ссылка будет в календаре", now - 2 * day)],
  };
  const unread: Record<string, number> = { [MAMA]: 2, [ANNA]: 1 };
  const muted = new Set([WORK]), archived = new Set<string>();
  let pinned: string[] = [];
  const toggle = (set: Set<string>, a: any) => void (a.on ? set.add(a.chat) : set.delete(a.chat));
  const chats = () => Object.keys(hist).map((id) => ({ id, last: hist[id].at(-1), unread: unread[id] ?? 0, muted: muted.has(id),
    pin: pinned.includes(id) ? pinned.indexOf(id) : null, archived: archived.has(id) }));
  const calls = [{ id: "c1", video: false, author: MAMA, chat: MAMA, mine: false, ts: now - day, duration_ms: 320_000, missed: false, active: false },
    { id: "c2", video: true, author: OLEG, chat: OLEG, mine: false, ts: now - 2 * day, duration_ms: null, missed: true, active: false }];
  const spaces = [{ id: "s1", name: "Личные чаты", remembered: true }, { id: "s2", name: "Пространство 3", remembered: true }];
  let session = "", connected = false;
  const handlers: Record<string, (a: any) => unknown> = {
    status: () => ({ spaces, last: "s1", current: "s1", dir: "C:\\Users\\me\\AppData\\Roaming\\mycel\\s1", in_space: true }),
    members: () => members,
    chats: () => [chats(), 0],
    history: (a) => hist[a.chat] ?? [],
    calls_list: () => calls,
    call_start: () => session = crypto.randomUUID().replaceAll("-", ""),
    call_accept: a => { session=a.id; connected=false; return [ANNA] },
    call_end: a => { if(session===a.id) { session="";connected=false } },
    call_session: () => session ? {id:session,waiting_ms:connected?null:170000} : null,
    call_stats: () => connected ? [{id:ANNA,account:ANNA,rtt:35,loss:0,relay:false}] : [],
    call_answered_elsewhere: () => false,
    dev_connected: a => {connected=a.on},
    net_info: () => ({received_bytes:5242880,sent_bytes:6291456,mailbox_received_bytes:24576,mailbox_sent_bytes:6144}),
    scheduled: () => [],
    peers: () => 2,
    mark_read: (a) => void (unread[a.chat] = 0),
    read_media: () => audio.arrayBuffer(),
    set_muted: (a) => toggle(muted, a),
    set_pinned: (a) => void (pinned = a.on ? [...new Set([...pinned, a.chat])] : pinned.filter((c) => c !== a.chat)),
    set_archived: (a) => (a.on && (pinned = pinned.filter((c) => c !== a.chat)), toggle(archived, a)),
    send: (a) => (hist[a.chat].push(m(ME, a.text, Date.now(), { sticker: a.sticker, reply: a.replyTo ? { id: a.replyTo, author: ANNA, text: "…" } : null })), "x"),
    react: () => null,
    safety_code: () => ({ link: "mycel://safety/123", svg: "" }),
    privacy: () => ({ last_seen: "everyone", calls: "everyone", read_receipts: true, findable: true }),
    upnp_ok: () => false,
    anchor_port_free: () => null,
    autostart: () => false,
    home_relay: () => null,
    "plugin:deep-link|get_current": () => null,
    "plugin:notification|is_permission_granted": () => true,
    "plugin:app|version": () => "0.1.8-dev",
  };
  mockIPC((cmd, args) => handlers[cmd]?.(args) ?? null, { shouldMockEvents: true });
}
