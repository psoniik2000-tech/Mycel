import { createSignal, For, Show } from "solid-js";
import { Plus } from "lucide-solid";

// Chat folders: local only, per space. Tabs above the chat list; "Все/Личные/Группы/Непрочитанные" are built in.
type Row = { id: string; unread: number; archived: boolean };
type Folder = { id: string; name: string; chats: string[] };
const BUILTIN = [["all", "Все"], ["dm", "Личные"], ["group", "Группы"], ["unread", "Непрочитанные"]] as const;

const read = <T,>(k: string, d: T): T => {
  try { return JSON.parse(localStorage.getItem(k) ?? "") as T; } catch { return d; }
};

export function useFolders(space: () => string, rows: () => Row[], chatName: (id: string) => string) {
  const kf = () => `folders:${space()}`, kt = () => `folderTab:${space()}`;
  const [list, setList] = createSignal<Folder[]>(read(kf(), []));
  const [cur, setCur] = createSignal<string>(read(kt(), "all"));
  const [edit, setEdit] = createSignal<Folder & { isNew?: boolean }>();
  const [menu, setMenu] = createSignal<string>();
  const save = (l: Folder[]) => (setList(l), localStorage.setItem(kf(), JSON.stringify(l)));
  const pick = (t: string) => (setCur(t), localStorage.setItem(kt(), JSON.stringify(t)));
  const live = () => rows().filter((r) => !r.archived);
  const tab = () => (BUILTIN.some(([k]) => k === cur()) || list().some((f) => f.id === cur()) ? cur() : "all");
  const matchFor = (t: string, r: Row) =>
    t === "all" || (t === "dm" ? !!r.id : t === "group" ? !r.id : t === "unread" ? r.unread > 0 : !!list().find((f) => f.id === t)?.chats.includes(r.id));
  const match = (r: Row) => matchFor(tab(), r);
  const count = (t: string) => live().filter((r) => matchFor(t, r)).reduce((n, r) => n + r.unread, 0);
  let timer = 0, held = false;
  const press = (id: string, custom: boolean) => {
    held = false;
    if (custom) timer = window.setTimeout(() => ((held = true), setMenu(id)), 500);
  };
  const del = (id: string) => (save(list().filter((f) => f.id !== id)), tab() === id && pick("all"), setMenu(undefined));
  const toggle = (f: Folder, id: string) => ({ ...f, chats: f.chats.includes(id) ? f.chats.filter((c) => c !== id) : [...f.chats, id] });
  const done = () => {
    const f = edit()!;
    const name = f.name.trim();
    if (!name) return;
    const { isNew, ...rest } = f;
    save(isNew ? [...list(), { ...rest, name }] : list().map((x) => (x.id === f.id ? { ...rest, name } : x)));
    pick(f.id);
    setEdit(undefined);
  };

  const Bar = () => (
    <Show when={live().length >= 2}>
      <div class="folders" role="group" aria-label="Папки чатов"
        onWheel={(e) => {
          const bar = e.currentTarget;
          if (!e.deltaX && bar.scrollWidth > bar.clientWidth) bar.scrollLeft += e.deltaY;
        }}>
        <For each={[...BUILTIN.map(([k, n]) => ({ id: k, name: n, custom: false })), ...list().map((f) => ({ id: f.id, name: f.name, custom: true }))]}>
          {(t) => (
            <button classList={{ active: tab() === t.id }} title={t.name} aria-pressed={tab() === t.id}
              aria-label={t.name + (count(t.id) ? `, непрочитанных: ${count(t.id)}` : "")}
              onClick={(e) => {
                if (held) return;
                pick(t.id);
                e.currentTarget.scrollIntoView({ block: "nearest", inline: "nearest" });
              }}
              onPointerDown={() => press(t.id, t.custom)} onPointerUp={() => clearTimeout(timer)} onPointerCancel={() => clearTimeout(timer)} onPointerLeave={() => clearTimeout(timer)}
              onContextMenu={(e) => { e.preventDefault(); t.custom && setMenu(t.id); }}>
              {t.id === "unread" ? "Новые" : t.name}
              <Show when={count(t.id) && (t.custom || t.id === "unread")}>
                <b class="badge">{count(t.id) > 99 ? "99+" : count(t.id)}</b>
              </Show>
            </button>
          )}
        </For>
        <button class="add" title="Новая папка" onClick={() => setEdit({ id: String(Date.now()), name: "", chats: [], isNew: true })}><Plus size={16} /></button>
      </div>
    </Show>
  );

  const Dialogs = () => (
    <>
      <Show when={menu()}>
        <div class="modal" onClick={() => setMenu(undefined)}>
          <div class="card dialog" onClick={(e) => e.stopPropagation()}>
            <h3>{list().find((f) => f.id === menu())?.name}</h3>
            <button onClick={() => (setEdit({ ...list().find((f) => f.id === menu())! }), setMenu(undefined))}>Изменить</button>
            <button class="del" onClick={() => del(menu()!)}>Удалить папку</button>
          </div>
        </div>
      </Show>
      <Show when={edit()}>
        {(f) => (
          <div class="modal" onClick={(e) => e.target === e.currentTarget && setEdit(undefined)}>
            <form class="card dialog" onSubmit={(e) => (e.preventDefault(), done())}>
              <h3>{f().isNew ? "Новая папка" : "Папка"}</h3>
              <input placeholder="Название" value={f().name} maxLength={30} ref={(el) => queueMicrotask(() => el.focus())}
                onInput={(e) => setEdit({ ...f(), name: e.currentTarget.value })} />
              <div class="folder-pick">
                <For each={live()}>{(r) => (
                  <label class="row"><input type="checkbox" checked={f().chats.includes(r.id)} onChange={() => setEdit({ ...f(), ...toggle(f(), r.id) })} /> <span class="ellipsis">{chatName(r.id)}</span></label>
                )}</For>
              </div>
              <div class="actions">
                <button type="submit" class="primary" disabled={!f().name.trim()}>Сохранить</button>
                <button type="button" onClick={() => setEdit(undefined)}>Отмена</button>
              </div>
            </form>
          </div>
        )}
      </Show>
    </>
  );

  return { match, Bar, Dialogs };
}
