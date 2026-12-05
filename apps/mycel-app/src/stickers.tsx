// Stickers: pictures shipped with the app (public/stickers, built by scripts/stickers.py), plus one's own pictures
// sent as media (`;sticker` mime). A built-in sticker's message carries the id `<set>/<name>`; its text is the sticker's emoji, shown when the picture is missing.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { ask } from "@tauri-apps/plugin-dialog";
import { Clock, Plus, Star } from "lucide-solid";
import { createSignal, For, JSX, Match, Show, Switch } from "solid-js";
import { emojiFile } from "./emoji";
import { rich } from "./rich";
import { STICKERS } from "./sticker-sets";

const idOf = (e: string) => `f3d/${emojiFile(e.replace(/\uFE0F/g, ""))}`;
const url = (id: string) => `/stickers/${id}.webp`;

export function Sticker(p: { id: string; emoji: string }) {
  const [missing, setMissing] = createSignal(false);
  return (
    <span class="sticker-art">
      <Show when={!missing()} fallback={<span>{rich(p.emoji)}</span>}>
        <img class="sticker-img" src={url(p.id)} alt={p.emoji} draggable={false} onError={() => setMissing(true)} />
      </Show>
    </span>
  );
}

// Which half of the picker and which tab are open, kept while the app runs: -1 recent, -2 one's own, else a set.
const [stickers, setStickers] = createSignal(false);
const [tab, setTab] = createSignal(0);

// Recently sent, newest first: a built-in sticker (id + emoji) or one's own picture (file).
type Recent = { id?: string; emoji?: string; file?: string };
const RECENT = "recent_stickers";
const read = (): Recent[] => { try { return JSON.parse(localStorage.getItem(RECENT) ?? "[]"); } catch { return []; } };
const [recent, setRecent] = createSignal<Recent[]>(read());
const used = (r: Recent) => {
  const l = [r, ...recent().filter((x) => (r.file ? x.file !== r.file : x.id !== r.id))].slice(0, 24);
  setRecent(l);
  try { localStorage.setItem(RECENT, JSON.stringify(l)); } catch { /* not kept */ }
};

// One's own stickers (my-stickers folder, see lib.rs), loaded when the tab first opens.
const [mine, setMine] = createSignal<string[]>();
const loadMine = () => invoke<string[]>("my_stickers").then(setMine, () => setMine([]));

/** The composer's picker: the emoji panel (`children`) or the stickers, with the switch below.
 *  `sendFile` sends one's own sticker (a picture file). */
export function Picker(p: { send: (id: string, emoji: string) => void; sendFile: (path: string) => void; error: (e: unknown) => void; children: JSX.Element }) {
  let input!: HTMLInputElement;
  const send = (r: Recent) => (used(r), r.file ? p.sendFile(r.file) : p.send(r.id!, r.emoji!));
  const add = async () => {
    const files = [...(input.files ?? [])];
    input.value = "";
    for (const f of files) {
      try { await invoke<string>("my_sticker_add", new Uint8Array(await f.arrayBuffer())); } catch (e) { p.error(e); }
    }
    await loadMine();
  };
  const remove = async (e: MouseEvent, f: string) => {
    e.preventDefault();
    if (!(await ask("Удалить стикер из «Моих»?", { title: "Mycel", kind: "warning" }))) return;
    setRecent(recent().filter((x) => x.file !== f));
    invoke("my_sticker_remove", { path: f }).then(loadMine, p.error);
  };
  const tile = (r: Recent) => (
    <button title={r.emoji ?? ""} onClick={() => send(r)} onContextMenu={r.file ? (e) => remove(e, r.file!) : undefined}>
      <img src={r.file ? convertFileSrc(r.file) : url(r.id!)} alt={r.emoji ?? ""} loading="lazy" draggable={false} />
    </button>
  );
  const open = (t: number) => (setTab(t), t === -2 && !mine() && loadMine());
  if (tab() === -2 && !mine()) loadMine();
  return (
    <>
      <Show when={stickers()} fallback={p.children}>
        <div class="emoji-tabs">
          <Show when={recent().length}>
            <button classList={{ active: tab() === -1 }} title="Недавние" onClick={() => open(-1)}><Clock size={18} /></button>
          </Show>
          <button classList={{ active: tab() === -2 }} title="Мои стикеры" onClick={() => open(-2)}><Star size={18} /></button>
          <For each={STICKERS}>{([title, list], i) => (
            <button classList={{ active: tab() === i() }} title={title} onClick={() => open(i())}>
              <img class="emoji" src={url(idOf(list.split(" ")[0]))} alt={title} />
            </button>
          )}</For>
        </div>
        <div class="emoji-grid sticker-grid">
          <Switch>
            <Match when={tab() === -1}><For each={recent()}>{tile}</For></Match>
            <Match when={tab() === -2}>
              <For each={mine() ?? []}>{(f) => tile({ file: f })}</For>
              <button title="Добавить картинки, GIF или WebP (удалить — правой кнопкой / долгим нажатием)" onClick={() => input.click()}><Plus size={28} /></button>
              <input ref={input} type="file" accept="image/png,image/jpeg,image/webp,image/gif" multiple hidden onChange={add} />
            </Match>
            <Match when={true}>
              <For each={(STICKERS[tab()] ?? STICKERS[0])[1].split(" ")}>{(e) => tile({ id: idOf(e), emoji: e })}</For>
            </Match>
          </Switch>
        </div>
      </Show>
      <div class="emoji-tabs picker-modes">
        <button classList={{ active: !stickers() }} onClick={() => setStickers(false)}>Эмодзи</button>
        <button classList={{ active: stickers() }} onClick={() => setStickers(true)}>Стикеры</button>
      </div>
    </>
  );
}
