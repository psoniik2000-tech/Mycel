// "Simple messenger" mode (DESIGN.md §4.2): a hidden space plus pairwise contacts, shown as a contact list. A UI setting of this device.
import { createSignal, Show } from "solid-js";
import { Hash, MessageCircle } from "lucide-solid";
import logo from "../app-icon.svg";

type Mode = "simple" | "spaces";
const read = (): Mode | null => {
  try {
    const v = localStorage.getItem("mode");
    return v === "simple" || v === "spaces" ? v : null;
  } catch {
    return null;
  }
};
// null: not chosen yet (first start shows the choice). Spaces mode is only ever an explicit choice.
const [mode, setModeSig] = createSignal<Mode | null>(read());
export { mode };
export const simple = () => mode() !== "spaces";
export const setMode = (m: Mode | null) => {
  try {
    m ? localStorage.setItem("mode", m) : localStorage.removeItem("mode");
  } catch {
    // the choice just lasts until restart
  }
  setModeSig(m);
};
/** Name of the space simple mode creates (seen only in spaces mode). */
export const SIMPLE_NAME = "Личные чаты";
/** A space's name as a group's: outside spaces mode the default names lose the word «пространство». */
export const groupTitle = (name: string) =>
  simple() ? name.replace(/^Моё пространство$/, "Моя группа").replace(/^Пространство (\d+)$/, "Группа $1") : name;

export function ModeChoice(p: { onSimple: () => void; onPassword: () => void; onSpaces: () => void; onJoin: () => void; onRestore: () => void; onCancel?: () => void }) {
  const choose = (m: "simple" | "spaces", run: () => void) => { if (!mode()) setMode(m); run(); };
  return (
    <div class="center">
      <div class="card intro">
        <img src={logo} class="logo" alt="" />
        <h1>Mycel</h1>
        <button class="primary" onClick={() => choose("simple", p.onSimple)}><MessageCircle size={18} /> Зарегистрировать аккаунт</button>
        <button onClick={() => choose("simple", p.onPassword)}>Войти в аккаунт</button>
        <button onClick={() => choose("spaces", p.onSpaces)}><Hash size={18} /> Создать пространство</button>
        <button onClick={() => choose("spaces", p.onJoin)}>Вступить по ссылке</button>
        <button class="link" onClick={p.onRestore}>Восстановить из копии</button>
        <Show when={p.onCancel}><button class="link" onClick={() => p.onCancel?.()}>Отмена</button></Show>
      </div>
    </div>
  );
}

export function ModeSettings() {
  return (
    <>
      <h3>Режим пространств</h3>
      <label class="check">
        <input type="checkbox" checked={!simple()} onChange={(e) => setMode(e.currentTarget.checked ? "spaces" : "simple")} />
        Пространства: управление сообществами, свой сервер (якорь)
      </label>
      <p class="muted">Выключено — обычный мессенджер: чаты, контакты и группы. Переписка и данные от режима не меняются.</p>
    </>
  );
}
