// Usernames on the main server and Telegram-style groups (DESIGN.md §4.6).
import { createEffect, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { invoke } from "@tauri-apps/api/core";
import { AtSign, Camera, Check, CircleUser, Hash, LogIn, MessageCircle, Plus, QrCode, Trash2, UserPlus, Users, X } from "lucide-solid";
import { rich } from "./rich";
import { groupTitle } from "./simple";
import { type ScopedSpace, spacePeers } from "./space-scope";

/** The main server: an anchor that also keeps the username directory. `url#id` once pinned;
 *  a cluster is several, by spaces (the first that answers serves). */
export const DEFAULT_SERVER = "http://5.130.50.199:3340";
export const server = () => localStorage.getItem("server") || DEFAULT_SERVER;
const urlOf = (s: string) => s.split("#")[0];
const serverUrls = () => server().split(/\s+/).filter(Boolean).map(urlOf);
/** The main servers' relays are used in every space too. */
export const withServer = (relays: string[]) => [...new Set([...relays, ...serverUrls()])];
/** ...and keep envelopes for everyone offline, besides the user's mailbox (which wakes phones). */
export const withBox = (mailbox: string | null) => [...new Set([mailbox, ...serverUrls()].filter((m): m is string => !!m))].join(" ");
/** Adds the other servers of the cluster to the setting (used from the next start). */
const learnCluster = async () => {
  const cur = server().split(/\s+/).filter(Boolean);
  const have = new Set(cur.map(urlOf));
  const add = (await invoke<string[]>("dir_cluster", { server: server() })).filter((m) => !have.has(urlOf(m)));
  if (add.length) localStorage.setItem("server", [...cur, ...add].join(" "));
};
const errText = (e: unknown) => (typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e));
const norm = (u: string) => u.trim().replace(/^@/, "").toLowerCase();
export const validUsername = (u: string) => /^[a-z0-9_]{5,32}$/.test(norm(u));
const userKey = (space: string) => `dir_user:${space}`;
// UI id ("" = me) -> @username (null: none), per run.
const names = new Map<string, Promise<string | null>>();
export const clearUsernames = () => names.clear();

/** Registers (or renames to) `username`; the server's answer pins its id on first use. */
export async function register(space: string, username: string) {
  const pinned = await invoke<string>("dir_register", { server: server(), username: norm(username) });
  rememberUsername(space, username, pinned);
  return pinned;
}

function rememberUsername(space: string, username: string, pinned: string) {
  // Pin the id of the server that answered.
  const all = server().split(/\s+/).filter(Boolean);
  const next = all.map((s) => (s === urlOf(pinned) ? pinned : s)).join(" ");
  if (next !== all.join(" ")) localStorage.setItem("server", next);
  localStorage.setItem(userKey(space), norm(username));
  names.set("", Promise.resolve(norm(username)));
}

/** Sends our record again, if we have a username (it carries addresses and the search setting). */
export const refreshRegistration = async (space: string) => {
  const u = localStorage.getItem(userKey(space)) ?? await invoke<string | null>("dir_name_of", { server: server(), id: "" });
  if (u) await register(space, u);
};
/** At every start, quietly: addresses change. */
export const keepRegistered = (space: string) => {
  void refreshRegistration(space).catch(() => {});
  void learnCluster().catch(() => {});
};

export const usernameOf = (id: string) => {
  if (!names.has(id)) names.set(id, invoke<string | null>("dir_name_of", { server: server(), id }).catch(() => null));
  return names.get(id)!;
};

/** " · @username" of a member or contact, once known. */
export function Username(p: { id: string; me?: boolean }) {
  const [u, setU] = createSignal<string | null>(null);
  createEffect(() => usernameOf(p.me ? "" : p.id).then(setU));
  return <Show when={u()}> · @{u()}</Show>;
}

/** Another device of an account: a `mycel://device/` link (QR or pasted) brings the account,
 *  its name, chats and history; the @username is the account's (§4.4, §4.6). */
type AccountPreparation = { prepare: (password: string) => Promise<string>; discard: () => Promise<void> };

function DeviceLogin(p: AccountPreparation & { onDone: () => Promise<void>; onBack: () => void; scan?: () => Promise<string>; onCancel?: () => void; canceling: boolean }) {
  const [link, setLink] = createSignal("");
  const [password, setPassword] = createSignal("");
  const [err, setErr] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const go = async (e: Event) => {
    e.preventDefault();
    if (busy() || p.canceling || !password()) return;
    const url = link().trim();
    if (!url.startsWith("mycel://device/")) return setErr("Вставьте ссылку из раздела «Устройства»");
    setBusy(true);
    setErr("");
    try {
      const space = await p.prepare(password());
      try {
        await invoke("join", { link: url });
      } catch (e) {
        await p.discard();
        throw e;
      }
      const u = await invoke<string | null>("dir_name_of", { server: server(), id: "" }).catch(() => null);
      if (u) localStorage.setItem(userKey(space), u), names.set("", Promise.resolve(u));
      await p.onDone();
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };
  return (
    <form class="card intro" onSubmit={go}>
      <h1>Вход по QR или ссылке</h1>
      <p class="muted">На основном устройстве откройте Настройки → Устройства → Добавить устройство. Отсканируйте QR или вставьте ссылку.</p>
      <textarea rows={3} placeholder="mycel://device/…" value={link()} onInput={(e) => setLink(e.currentTarget.value)} autofocus />
      <input type="password" autocomplete="new-password" placeholder="Пароль на этом устройстве" value={password()} onInput={(e) => setPassword(e.currentTarget.value)} />
      <Show when={p.scan}>
        <button type="button" disabled={busy()} onClick={async () => {
          try {
            setLink(await p.scan!());
          } catch (e) {
            if (errText(e) !== "cancelled") setErr(errText(e));
          }
        }}><Camera size={18} /> Сканировать QR</button>
      </Show>
      <Show when={err()}><p class="error">{err()}</p></Show>
      <button class="primary" disabled={busy() || !link().trim() || !password()}>{busy() ? "Входим…" : "Войти"}</button>
      <button type="button" class="link" disabled={busy()} onClick={p.onBack}>Назад</button>
      <Show when={p.onCancel}>
        <button type="button" disabled={busy() || p.canceling} onClick={() => p.onCancel?.()}>Отмена</button>
      </Show>
    </form>
  );
}

function PasswordLogin(p: AccountPreparation & { onDone: () => Promise<void>; onBack: () => void; onDevice: () => void; onCancel?: () => void; canceling: boolean }) {
  const [user, setUser] = createSignal("");
  const [password, setPassword] = createSignal("");
  const [endpoint, setEndpoint] = createSignal(server());
  const [recovery, setRecovery] = createSignal(false);
  const [words, setWords] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal("");
  const login = async (e: Event) => {
    e.preventDefault();
    if (busy() || p.canceling) return;
    setBusy(true);
    setErr("");
    try {
      const phrase = words().trim().toLowerCase().split(/\s+/).join(" ");
      const loginServer = endpoint().trim();
      const space = await p.prepare(recovery() ? phrase : password());
      try {
        const [username, pin] = recovery()
          ? await invoke<[string, string]>("dir_phrase_login", { server: loginServer, phrase })
          : [norm(user()), await invoke<string>("dir_password_login", { server: loginServer, username: norm(user()), password: password() })];
        if (loginServer !== server()) localStorage.setItem("server", loginServer);
        rememberUsername(space, username, pin);
      } catch (e) {
        await p.discard();
        throw e;
      }
      setPassword("");
      setWords("");
      await p.onDone();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form class="card intro" onSubmit={login}>
      <h1>{recovery() ? "Восстановить аккаунт" : "Вход по логину и паролю"}</h1>
      <Show when={recovery()} fallback={<>
      <p class="muted">Введите пароль входа, который задали в настройках профиля.</p>
      <input aria-label="Имя пользователя" placeholder="@имя_пользователя" autocomplete="username" autocapitalize="off" maxLength={33} value={user()} onInput={(e) => setUser(e.currentTarget.value)} autofocus />
      <input type="password" aria-label="Пароль аккаунта" placeholder="Пароль аккаунта" autocomplete="current-password" value={password()} onInput={(e) => setPassword(e.currentTarget.value)} />
      </>}>
        <p class="muted">Введите 24 слова, по которым включили восстановление аккаунта. Файл не нужен.</p>
        <textarea aria-label="24 слова восстановления" rows={4} autocomplete="off" autocapitalize="off" spellcheck={false} value={words()} onInput={(e) => setWords(e.currentTarget.value)} placeholder="24 слова по порядку" />
      </Show>
      <details>
        <summary>Сервер аккаунта</summary>
        <input aria-label="Адрес сервера аккаунта" value={endpoint()} onInput={(e) => setEndpoint(e.currentTarget.value)} disabled={busy()} />
        <p class="muted small">Если вы меняли сервер, укажите адрес из настроек другого устройства.</p>
      </details>
      <Show when={err()}><p class="error" role="alert">{err()}</p></Show>
      <button class="primary" disabled={busy() || p.canceling || !endpoint().trim() || (recovery() ? words().trim().split(/\s+/).length !== 24 : !validUsername(user()) || !password())}>{busy() ? "Входим…" : recovery() ? "Восстановить доступ" : "Войти"}</button>
      <button type="button" disabled={busy()} onClick={() => { setRecovery(!recovery()); setWords(""); setPassword(""); setErr(""); }}>{recovery() ? "Войти по паролю" : "Восстановить аккаунт по 24 словам"}</button>
      <button type="button" disabled={busy()} onClick={p.onDevice}><QrCode size={18} /> Войти по QR или ссылке</button>
      <button type="button" class="link" disabled={busy()} onClick={p.onBack}>Назад</button>
      <Show when={p.onCancel}><button type="button" disabled={busy() || p.canceling} onClick={() => p.onCancel?.()}>Отмена</button></Show>
    </form>
  );
}

/** First start: name and @username, a personal space made silently. `onOther`: the old ways. */
export function QuickStart(p: AccountPreparation & { startByPassword: boolean; onDone: () => Promise<void>; color: number; scan?: () => Promise<string>; onCancel?: () => void; canceling: boolean }) {
  const [device, setDevice] = createSignal(false);
  const [byPassword, setByPassword] = createSignal(p.startByPassword);
  const [user, setUser] = createSignal("");
  const [password, setPassword] = createSignal("");
  const [registered, setRegistered] = createSignal<string>();
  const [err, setErr] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [made, setMade] = createSignal(false);
  const go = async (e: Event) => {
    e.preventDefault();
    if (busy() || p.canceling) return;
    setBusy(true);
    setErr("");
    try {
      const space = await p.prepare(password());
      const username = norm(user());
      if (!made()) {
        try {
          await invoke("create_space");
        } catch (e) {
          await p.discard();
          throw e;
        }
        setMade(true);
      }
      if (!registered()) {
        await invoke("set_profile", { space, name: username, avatar: "", color: p.color });
        setRegistered(await register(space, username));
      }
      await invoke("dir_enroll_password", { server: registered(), username, password: password() });
      await p.onDone();
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };
  return (
    <Show when={!device()} fallback={<DeviceLogin prepare={p.prepare} discard={p.discard} onDone={p.onDone} onBack={() => setDevice(false)} scan={p.scan} onCancel={p.onCancel} canceling={p.canceling} />}>
    <Show when={!byPassword()} fallback={<PasswordLogin prepare={p.prepare} discard={p.discard} onDone={p.onDone} onBack={() => setByPassword(false)} onDevice={() => setDevice(true)} onCancel={p.onCancel} canceling={p.canceling} />}>
    <form class="card intro" onSubmit={go}>
      <h1>Регистрация аккаунта</h1>
      <input placeholder="@имя_пользователя" autocomplete="username" maxLength={33} value={user()} disabled={!!registered()} onInput={(e) => setUser(e.currentTarget.value)} autofocus />
      <input type="password" autocomplete="new-password" placeholder="Пароль аккаунта" value={password()} disabled={made()} onInput={(e) => setPassword(e.currentTarget.value)} />
      <p class="muted small">Пароль от 12 символов. Он подходит и для входа на новом устройстве.</p>
      <Show when={user() && !validUsername(user())}><p class="muted small">5–32 знака: латиница, цифры и _</p></Show>
      <Show when={err()}><p class="error">{err()}</p></Show>
      <button class="primary" disabled={busy() || !validUsername(user()) || [...password()].length < 12}>{busy() ? "Регистрируем…" : "Зарегистрироваться"}</button>
      <Show when={made() && err()}>
        <button type="button" disabled={busy() || p.canceling} onClick={async () => {
          setBusy(true);
          try { await p.onDone(); } catch (e) { setErr(errText(e)); } finally { setBusy(false); }
        }}>{registered() ? "Продолжить и настроить вход позже" : "Продолжить без имени пользователя"}</button>
      </Show>
      <Show when={!made()}>
        <button type="button" onClick={() => setByPassword(true)}><LogIn size={18} /> Войти по логину и паролю</button>
        <button type="button" onClick={() => setDevice(true)}><QrCode size={18} /> Войти по QR или ссылке</button>
      </Show>
      <Show when={p.onCancel && !registered()}>
        <button type="button" disabled={busy() || p.canceling} onClick={() => p.onCancel?.()}>Отмена</button>
      </Show>
    </form>
    </Show>
    </Show>
  );
}

/** Chat list: asks an account without @username to set one; the cross closes it for good. */
export function UsernameBanner(p: { onOpen: () => void }) {
  const [show, setShow] = createSignal(false);
  onMount(() => {
    if (localStorage.getItem("username_hint") === "0" || Object.keys(localStorage).some((k) => k.startsWith(userKey("")))) return;
    // An unreachable server says nothing about the name: stay quiet then.
    invoke<string | null>("dir_name_of", { server: server(), id: "" }).then((u) => setShow(!u), () => {});
  });
  return (
    <Show when={show()}>
      <div class="update-banner account-tip">
        <span class="grow" style={{ cursor: "pointer" }} role="button" tabIndex={0} onClick={p.onOpen} onKeyDown={(e) => e.key === "Enter" && p.onOpen()}>
          Добавить имя пользователя
        </span>
        <button class="icon" title="Закрыть" onClick={() => (localStorage.setItem("username_hint", "0"), setShow(false))}><X size={18} /></button>
      </div>
    </Show>
  );
}

/** Chats search: people on the main server by @username, like Telegram's global search. */
export function DirSearch(p: { q: string; onOpen: (chat: string) => void }) {
  const [rows, setRows] = createSignal<[string, string][]>([]);
  const [err, setErr] = createSignal("");
  const [adding, setAdding] = createSignal("");
  const [slow, setSlow] = createSignal(false);
  createEffect(() => {
    const q = norm(p.q);
    setErr("");
    setRows([]);
    if (q.length < 2 || !/^[a-z0-9_]+$/.test(q)) return;
    let active = true;
    const timer = setTimeout(() => {
      invoke<[string, string][]>("dir_search", { server: server(), prefix: q }).then(
        (found) => { if (active) setRows(found); },
        (e) => { if (active) setErr(errText(e)); },
      );
    }, 400);
    onCleanup(() => {
      active = false;
      clearTimeout(timer);
    });
  });
  const add = async (u: string) => {
    setAdding(u);
    setErr("");
    const timer = setTimeout(() => setSlow(true), 8000);
    try {
      p.onOpen(await invoke<string>("dir_add", { server: server(), username: u }));
    } catch (e) {
      setErr(errText(e));
    } finally {
      clearTimeout(timer);
      setSlow(false);
      setAdding("");
    }
  };
  return (
    <Show when={rows().length || err()}>
      <p class="section muted">Глобальный поиск</p>
      <For each={rows()}>
        {([u, n]) => (
          <button class="row chat-row" disabled={!!adding()} onClick={() => add(u)}>
            <div class="avatar group"><AtSign size={20} /></div>
            <div class="grow">
              <div class="row-top"><b class="ellipsis">{n || u}</b></div>
              <div class="row-bottom"><span class="muted ellipsis">{adding() === u ? "Добавляем…" : `@${u}`}</span></div>
            </div>
          </button>
        )}
      </For>
      <Show when={slow()}><p class="muted small pad" role="status">Проверяем, как доставить приглашение…</p></Show>
      <Show when={err()}><p class="muted small pad" role="alert">{err()}</p></Show>
    </Show>
  );
}

/** Settings → Профиль: our @username and the main server address. */
export function UsernameSettings(p: { space: string }) {
  const [cur, setCur] = createSignal<string | null>(localStorage.getItem(userKey(p.space)));
  const [user, setUser] = createSignal("");
  const [srv, setSrv] = createSignal(server());
  const [msg, setMsg] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [password, setPassword] = createSignal("");
  const [repeat, setRepeat] = createSignal("");
  const [passwordMsg, setPasswordMsg] = createSignal("");
  const [needsLink, setNeedsLink] = createSignal(false);
  const [linkQueued, setLinkQueued] = createSignal(false);
  const repairLink = async (e: Event) => {
    e.preventDefault();
    const username = cur();
    if (busy() || !username || !password()) return;
    setBusy(true);
    setPasswordMsg("");
    try {
      const pinned = await invoke<string>("dir_resume_account_link", { server: server(), username, password: password() });
      rememberUsername(p.space, username, pinned);
      setPassword("");
      setNeedsLink(false);
      setLinkQueued(true);
    } catch (e) {
      setPasswordMsg(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const enablePassword = async (e: Event) => {
    e.preventDefault();
    const username = cur();
    if (busy() || !username || password() !== repeat() || password().length < 12) return;
    setBusy(true);
    setPasswordMsg("");
    try {
      const pinned = await register(p.space, username);
      await invoke("dir_enroll_password", { server: pinned, username, password: password() });
      setPassword("");
      setRepeat("");
      setPasswordMsg("Теперь можно войти по @имени и паролю на новом устройстве");
    } catch (e) {
      setPasswordMsg(errText(e));
    } finally {
      setBusy(false);
    }
  };
  onMount(() => {
    void usernameOf("").then((u) => u && setCur(u));
    void invoke<"pending" | "required" | null>("dir_account_link_state").then((state) => {
      setNeedsLink(state === "required");
      setLinkQueued(state === "pending");
    }, () => {});
  });
  const save = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    try {
      await register(p.space, user());
      setCur(norm(user()));
      setUser("");
      setMsg("Сохранено");
    } catch (e) {
      setMsg(errText(e));
    }
    setBusy(false);
  };
  return (
    <>
    <form class="profile" onSubmit={save}>
      <h3>Имя пользователя</h3>
      <p class="muted">{cur() ? `@${cur()} — по нему вас находят в поиске` : "Не задано: вас можно добавить только по ссылке"}</p>
      <input aria-label="Имя пользователя" placeholder={cur() ? "Новое имя пользователя" : "@имя_пользователя"} maxLength={33} value={user()} onInput={(e) => (setUser(e.currentTarget.value), setMsg(""))} />
      <Show when={msg()}><p class="muted small">{msg()}</p></Show>
      <button class="primary" disabled={busy() || !validUsername(user())}>{cur() ? "Сменить" : "Сохранить"}</button>
      <h3>Сервер имён</h3>
      <p class="muted small">Адрес сервера для поиска по имени пользователя и входа по паролю.</p>
      <input aria-label="Адрес сервера имён" value={srv()} onInput={(e) => setSrv(e.currentTarget.value)} />
      <button type="button" disabled={srv().trim() === server()} onClick={() => {
        srv().trim() && srv().trim() !== DEFAULT_SERVER ? localStorage.setItem("server", srv().trim()) : localStorage.removeItem("server");
        names.clear();
        setSrv(server());
      }}>Сохранить адрес</button>
    </form>
    <Show when={needsLink()}>
      <form class="profile" onSubmit={repairLink}>
        <h3>Подключить синхронизацию</h3>
        <p class="muted small">Введите пароль аккаунта и откройте Mycel на устройстве, где он создан.</p>
        <input type="password" autocomplete="current-password" aria-label="Пароль аккаунта" placeholder="Пароль аккаунта" value={password()} onInput={(e) => setPassword(e.currentTarget.value)} />
        <Show when={passwordMsg()}><p class="error" role="alert">{passwordMsg()}</p></Show>
        <button disabled={busy() || !cur() || !password()}>Подключить</button>
      </form>
    </Show>
    <Show when={linkQueued()}><p class="muted small" role="status">Синхронизация начнётся, когда Mycel на исходном устройстве выйдет в сеть.</p></Show>
    <Show when={cur() && !needsLink() && !linkQueued()}>
      <form class="profile" onSubmit={enablePassword}>
        <h3>Вход на новом устройстве</h3>
        <p class="muted small">Задайте пароль входа длиной от 12 символов. Включить эту возможность можно на устройстве, где создан аккаунт.</p>
        <input type="password" autocomplete="new-password" aria-label="Пароль аккаунта" placeholder="Пароль аккаунта" value={password()} onInput={(e) => setPassword(e.currentTarget.value)} />
        <input type="password" autocomplete="new-password" aria-label="Повторите пароль" placeholder="Повторите пароль" value={repeat()} onInput={(e) => setRepeat(e.currentTarget.value)} />
        <Show when={passwordMsg()}><p class="muted small" role="status">{passwordMsg()}</p></Show>
        <button disabled={busy() || password().length < 12 || password() !== repeat()}>Включить вход по паролю</button>
      </form>
    </Show>
    </>
  );
}

type SpaceRow = ScopedSpace;
const spacesChanged = () => window.dispatchEvent(new Event("mycel-spaces"));

/** Groups (other spaces) as rows in the chat list: a tap switches to one. */
export function SpaceRows(p: { current: string; personal: string; groupsOnly?: boolean; last: (id: string) => { text: string; time: string } | undefined; onEnter: (id: string) => void }) {
  const [list, setList] = createSignal<SpaceRow[]>([]);
  let disposed = false;
  const load = () => invoke<{ current: string; spaces: SpaceRow[] }>("status").then((s) => {
    if (disposed || s.current !== p.current) return;
    setList(spacePeers(s.spaces, p.current, p.personal).filter((x) => !p.groupsOnly || x.name !== p.personal));
  }, () => {});
  onMount(() => {
    load();
    window.addEventListener("mycel-spaces", load);
  });
  onCleanup(() => { disposed = true; window.removeEventListener("mycel-spaces", load); });
  return (
    <For each={list()}>
      {(s) => (
        <button class="row chat-row" onClick={() => p.onEnter(s.id)}>
          <div class="avatar group">{s.name === p.personal ? <MessageCircle size={20} /> : <Users size={20} />}</div>
          <div class="grow">
            <div class="row-top"><b class="ellipsis">{groupTitle(s.name)}</b><small class="when">{p.last(s.id)?.time}</small></div>
            <div class="row-bottom"><span class="muted ellipsis">{rich(p.last(s.id)?.text ?? (s.name === p.personal ? "Контакты и переписка" : "Группа"))}</span></div>
          </div>
        </button>
      )}
    </For>
  );
}

export function accountLabel(id: string, index: number, own?: string | null): string {
  if (own?.trim()) return own;
  try { return localStorage.getItem(`acct_name:${id}`) || `Аккаунт ${index + 1}`; }
  catch { return `Аккаунт ${index + 1}`; }
}

/** This device's accounts (personal spaces, each with its own
 *  @username and chats), a tap switches; «Добавить аккаунт» starts a new one. */
// Only the open account runs; the others catch up from their mailboxes when opened.
export function Accounts<T extends SpaceRow>(p: { current: string; accounts: T[]; myName?: string | null; onEnter: (id: string) => void; onAdd: () => void; onRemove: (account: T) => void }) {
  const label = (id: string, i: number) => accountLabel(id, i, id === p.current ? p.myName : null);
  return (
    <div class="list">
      <For each={p.accounts}>
        {(a, i) => (
          <div class="row">
            <button class="row item grow" disabled={a.id === p.current} onClick={() => p.onEnter(a.id)}>
              <CircleUser size={22} />
              <div class="grow">
                <div>{a.archiveOnly ? "Копия переписки" : label(a.id, i())}</div>
                <Show when={!a.archiveOnly}><div class="muted small ellipsis">{localStorage.getItem(userKey(a.id)) ? `@${localStorage.getItem(userKey(a.id))}` : "без имени пользователя"}</div></Show>
              </div>
              <Show when={a.id === p.current}><Check size={18} /></Show>
            </button>
            <button class="icon" aria-label={`Удалить ${label(a.id, i())} с этого устройства`} title="Удалить с этого устройства" onClick={() => p.onRemove(a)}><Trash2 size={18} /></button>
          </div>
        )}
      </For>
      <button class="row item" onClick={p.onAdd}>
        <Plus size={22} />
        <div class="grow"><div>Добавить аккаунт</div></div>
      </button>
    </div>
  );
}

/** «Новая группа»: pick contacts, name it; they get an invite in their chat with us. */
export function NewGroup(p: { people: { id: string; me: boolean; name: string | null }[]; onEnter: (id: string) => void }) {
  const [open, setOpen] = createSignal(false);
  const [name, setName] = createSignal("");
  const [picked, setPicked] = createSignal<string[]>([]);
  const [err, setErr] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const toggle = (id: string) => setPicked(picked().includes(id) ? picked().filter((x) => x !== id) : [...picked(), id]);
  const create = async () => {
    setBusy(true);
    setErr("");
    try {
      const id = await invoke<string>("create_group", { name: name().trim(), members: picked() });
      setOpen(false);
      spacesChanged();
      p.onEnter(id);
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };
  return (
    <>
      <button class="row chat-row" onClick={() => (setOpen(true), setPicked([]), setName(""), setErr(""))}>
        <div class="avatar group"><UserPlus size={20} /></div>
        <div class="grow"><div class="row-top"><b>Новая группа</b></div></div>
      </button>
      <Show when={open()}>
        <div class="modal" onClick={(e) => e.target === e.currentTarget && !busy() && setOpen(false)}>
          <div class="card dialog">
            <h3>Новая группа</h3>
            <input placeholder="Название группы" maxLength={64} value={name()} onInput={(e) => setName(e.currentTarget.value)} autofocus />
            <p class="muted small">Кого пригласить: им придёт приглашение в ваш чат</p>
            <div class="scroll" style={{ "max-height": "40vh" }}>
              <For each={p.people.filter((m) => !m.me)} fallback={<p class="muted small">Сначала добавьте контакты</p>}>
                {(m) => (
                  <label class="check">
                    <input type="checkbox" checked={picked().includes(m.id)} onChange={() => toggle(m.id)} />
                    {m.name ?? "Без имени"}
                  </label>
                )}
              </For>
            </div>
            <Show when={err()}><p class="error">{err()}</p></Show>
            <div class="actions">
              <button class="primary" disabled={busy() || !name().trim()} onClick={create}>{busy() ? "Создаём…" : "Создать"}</button>
              <button disabled={busy()} onClick={() => setOpen(false)}>Отмена</button>
            </div>
          </div>
        </div>
      </Show>
    </>
  );
}

const JOIN_RE = /mycel:\/\/join\/[A-Z2-7]+/;
/** A group invite link inside a message text. */
export const joinLink = (text: string) => text.match(JOIN_RE)?.[0];

/** «Вступить» under a group invite: joins as a new space beside this one; it appears in the chat list. */
export function JoinGroup(p: { text: string; mine: boolean }) {
  const link = () => joinLink(p.text)!;
  const [state, setState] = createSignal(localStorage.getItem(`group:${link()}`) ? "done" : "");
  const join = async (e: MouseEvent) => {
    e.stopPropagation();
    setState("busy");
    try {
      await invoke("join_group", { link: link(), name: p.text.match(/«(.+?)»/)?.[1] ?? "" });
      localStorage.setItem(`group:${link()}`, "1");
      setState("done");
      spacesChanged();
    } catch (e) {
      setState(errText(e));
    }
  };
  return (
    <Show when={!p.mine}>
      <div class="actions">
        <button class="primary" disabled={state() === "busy" || state() === "done"} onClick={join}>
          {state() === "done" ? <><Check size={16} /> Вы в группе — она в списке чатов</> : state() === "busy" ? "Вступаем…" : <><LogIn size={16} /> Вступить</>}
        </button>
      </div>
      <Show when={state() && !["busy", "done"].includes(state())}><p class="error small">{state()}</p></Show>
    </Show>
  );
}

