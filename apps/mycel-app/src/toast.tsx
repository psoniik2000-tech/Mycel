// Short feedback and foreground message cards share a bounded, independently dismissible stack.
import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { Bell, MessageCircle, X } from "lucide-solid";

export type MessageAlert = { space: string; chat: string; message: string; title: string; body: string };
type Card = { text: string; alert?: MessageAlert; open?: () => void };
const [cards, setCards] = createSignal<Card[]>([]);

function push(card: Card) {
  setCards((all) => [...all.filter((c) => card.alert
    ? c.alert?.message !== card.alert.message || c.alert.space !== card.alert.space
    : c.alert || c.text !== card.text), card].slice(-3));
}

export function messageAlert(alert: MessageAlert, open: () => void) {
  push({ text: alert.body, alert, open });
}

/** Remove previews when the conversation is read, a message is deleted, or the app locks. */
export function dismissAlerts(space?: string, chat?: string, message?: string) {
  setCards((all) => all.filter(({ alert }) => !alert || (space != null && alert.space !== space)
    || (chat != null && alert.chat !== chat) || (message != null && alert.message !== message)));
}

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
  push({ text: known ? known[1] : m });
}

function Notice(p: { card: Card }) {
  const dismiss = () => setCards((all) => all.filter((c) => c !== p.card));
  const open = () => { dismiss(); p.card.open?.(); };
  let timer = 0, pointer: number | undefined, x = 0, y = 0, moved = false;
  const [shift, setShift] = createSignal(0);
  const pause = () => clearTimeout(timer);
  const schedule = () => { pause(); timer = window.setTimeout(dismiss, p.card.alert ? 6500 : 4500); };
  onMount(schedule);
  onCleanup(pause);

  const start = (e: PointerEvent & { currentTarget: HTMLButtonElement }) => {
    if (!e.isPrimary || e.button !== 0) return;
    pause();
    pointer = e.pointerId;
    x = e.clientX;
    y = e.clientY;
    moved = false;
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const move = (e: PointerEvent) => {
    if (pointer !== e.pointerId) return;
    const dx = e.clientX - x, dy = e.clientY - y;
    if (!moved && (Math.abs(dx) < 8 || Math.abs(dy) > Math.abs(dx))) return;
    moved = true;
    setShift(dx);
  };
  const end = (e: PointerEvent & { currentTarget: HTMLButtonElement }) => {
    if (pointer !== e.pointerId) return;
    pointer = undefined;
    if (e.type === "pointercancel") moved = true;
    if (e.type === "pointerup" && moved && Math.abs(shift()) >= Math.min(72, e.currentTarget.offsetWidth * .26)) {
      dismiss();
    } else {
      setShift(0);
      schedule();
    }
  };
  // Android may omit the synthesized click straight after a swipe. Handle the
  // actual touch end, and cancel its follow-up click so the next card stays put.
  const tap = (e: TouchEvent, action: () => void) => {
    e.preventDefault();
    const t = e.changedTouches[0];
    if (!e.touches.length && t && Math.hypot(t.clientX - x, t.clientY - y) < 10) action();
  };
  return (
    <div class="notice" classList={{ dragging: !!shift() }} role="status"
      onPointerEnter={(e) => e.pointerType === "mouse" && pause()}
      onPointerLeave={(e) => e.pointerType === "mouse" && schedule()}
      onFocusIn={pause} onFocusOut={schedule} onKeyDown={(e) => e.key === "Escape" && dismiss()}
      style={{ transform: `translateX(${shift()}px)`, opacity: 1 - Math.min(.65, Math.abs(shift()) / 320) }}>
      <button class="notice-content" onClick={(e) => {
        if (moved && e.detail !== 0) return;
        open();
      }}
        onTouchEnd={(e) => tap(e, () => { if (!moved) open(); })}
        onPointerDown={start} onPointerMove={move} onPointerUp={end} onPointerCancel={end} onLostPointerCapture={end}>
        <span class="notice-symbol" aria-hidden="true">{p.card.alert ? <MessageCircle size={19} /> : <Bell size={18} />}</span>
        <span class="notice-copy">
          <Show when={p.card.alert}>{(alert) => <b class="ellipsis">{alert().title}</b>}</Show>
          <span>{p.card.text}</span>
        </span>
      </button>
      <button class="icon notice-close" aria-label="Закрыть уведомление" onClick={dismiss}
        onPointerDown={(e) => { x = e.clientX; y = e.clientY; }}
        onTouchEnd={(e) => tap(e, dismiss)}><X size={18} /></button>
    </div>
  );
}

export const Toast = () => (
  <section class="notice-stack" classList={{ incoming: cards().some((c) => c.alert) }} aria-label="Уведомления">
    <For each={cards()}>{(card) => <Notice card={card} />}</For>
  </section>
);
