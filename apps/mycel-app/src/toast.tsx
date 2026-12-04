// A soft message at the bottom instead of alert(): gone after ~4 s.
import { createSignal, Show } from "solid-js";

const [text, setText] = createSignal("");
let timer: number | undefined;

// Raw errors people would not understand, in plain Russian.
const HUMAN: [RegExp, string][] = [
  [/timed? ?out|timeout/i, "Не получилось: долго нет ответа. Проверьте интернет и повторите"],
  [/network|connect|unreachable|dns|offline/i, "Нет связи. Проверьте интернет и повторите"],
  [/permission|denied|access/i, "Нет доступа"],
  [/no node|not open|locked/i, "Пространство ещё не открыто"],
];

/** Shows `m` (a string or an error); a raw network-like error becomes a readable phrase. */
export function toast(m: string) {
  const known = HUMAN.find(([re]) => re.test(m));
  setText(known ? known[1] : m);
  clearTimeout(timer);
  timer = window.setTimeout(() => setText(""), 4000);
}

export const Toast = () => (
  <Show when={text()}>
    <div role="status" onClick={() => setText("")}
      style={{ position: "fixed", left: "50%", transform: "translateX(-50%)", bottom: "calc(24px + env(safe-area-inset-bottom))", "max-width": "min(92vw, 420px)",
        padding: "10px 16px", "border-radius": "12px", background: "#323232", color: "#fff", "font-size": "14px", "z-index": 10000, "box-shadow": "0 4px 16px #0006", "text-align": "center" }}>
      {text()}
    </div>
  </Show>
);
