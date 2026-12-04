// Polls: the bubble with live results and the «Создать опрос» dialog.
import { createSignal, Index, Show } from "solid-js";
import { invoke } from "@tauri-apps/api/core";
import { Check } from "lucide-solid";

// counts/voters per option; mine: own choices; voters are empty when anonymous.
export type Poll = { options: string[]; multi: boolean; anonymous: boolean; closed: boolean; counts: number[]; mine: number[]; voters: string[][]; total: number };

export function PollCard(p: { id: string; text: string; poll: Poll; author: boolean; readOnly: boolean; name: (id: string) => string; act: (run: Promise<unknown>) => void }) {
  const q = () => p.poll;
  const shown = () => q().closed || q().mine.length > 0 || p.readOnly;
  const pick = (i: number) => {
    if (q().closed || p.readOnly) return;
    const on = q().mine.includes(i);
    const choices = q().multi ? (on ? q().mine.filter((x) => x !== i) : [...q().mine, i]) : on ? [] : [i];
    p.act(invoke("vote", { id: p.id, choices }));
  };
  const pct = (i: number) => (q().total ? Math.round((100 * q().counts[i]) / q().total) : 0);
  return (
    <div class="poll" onClick={(e) => e.stopPropagation()}>
      <b>{p.text.replace(/^📊 /, "")}</b>
      <div class="muted small">
        {q().anonymous ? "Анонимный опрос" : "Опрос"}{q().multi ? " · несколько ответов" : ""}{q().closed ? " · завершён" : ""}
      </div>
      <Index each={q().options}>
        {(o, i) => (
          <button class="poll-opt" classList={{ on: q().mine.includes(i) }} disabled={q().closed || p.readOnly} onClick={() => pick(i)}
            title={q().voters[i]?.map(p.name).join(", ")}>
            <span class="poll-bar" style={{ width: shown() ? `${pct(i)}%` : "0" }} />
            <Show when={q().mine.includes(i)}><Check size={14} /></Show>
            <span class="grow">{o()}</span>
            <Show when={shown()}><span class="small">{pct(i)}%</span></Show>
          </button>
        )}
      </Index>
      <div class="muted small poll-foot">
        <span class="grow">{q().total ? `Проголосовали: ${q().total}` : "Пока нет голосов"}</span>
        <Show when={p.author && !q().closed && !p.readOnly}>
          <button class="link" onClick={() => p.act(invoke("close_poll", { id: p.id }))}>Завершить</button>
        </Show>
      </div>
    </div>
  );
}

export function PollDialog(p: { onClose: () => void; onSend: (question: string, options: string[], multi: boolean, anonymous: boolean) => void }) {
  const [question, setQuestion] = createSignal("");
  const [options, setOptions] = createSignal(["", ""]);
  const [multi, setMulti] = createSignal(false);
  const [anonymous, setAnonymous] = createSignal(false);
  const filled = () => options().map((o) => o.trim()).filter(Boolean);
  const edit = (i: number, v: string) => {
    const next = options().map((o, j) => (j === i ? v : o));
    // A new empty field appears once the last one is filled, up to 10.
    if (next[next.length - 1].trim() && next.length < 10) next.push("");
    setOptions(next);
  };
  const ok = () => question().trim() && filled().length >= 2;
  return (
    <div class="modal" onClick={p.onClose}>
      <div class="card dialog" onClick={(e) => e.stopPropagation()}>
        <h3>Создать опрос</h3>
        <input placeholder="Вопрос" aria-label="Вопрос" maxLength={300} value={question()} onInput={(e) => setQuestion(e.currentTarget.value)} />
        {/* Index, not For: For keys by the string, so each keystroke made a new field and lost focus. */}
        <Index each={options()}>
          {(o, i) => <input placeholder={`Вариант ${i + 1}`} maxLength={100} value={o()} onInput={(e) => edit(i, e.currentTarget.value)} />}
        </Index>
        <label class="check"><input type="checkbox" checked={multi()} onChange={(e) => setMulti(e.currentTarget.checked)} /> Несколько ответов</label>
        <label class="check"><input type="checkbox" checked={anonymous()} onChange={(e) => setAnonymous(e.currentTarget.checked)} /> Анонимный</label>
        <button class="primary" disabled={!ok()} onClick={() => p.onSend(question().trim(), filled(), multi(), anonymous())}>Отправить</button>
        <button onClick={p.onClose}>Отмена</button>
      </div>
    </div>
  );
}
