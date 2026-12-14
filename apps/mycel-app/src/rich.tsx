// Emoji drawn as Twemoji SVGs shipped with the app (/emoji, see vite.config.ts), like in Telegram.
import { createEffect, createSignal, Match, onCleanup, onMount, Show, Switch, type JSX } from "solid-js";
import { toast } from "./toast";
import { splitLinks } from "./web-links";
import { invoke } from "@tauri-apps/api/core";
import { EMOJI_RE, emojiFile, isArt } from "./emoji";
import { motionEnabled } from "./motion";

export function Emoji(p: { e: string }) {
  const [missing, setMissing] = createSignal(false); // not in the set: the system font draws it
  return (
    <Show when={!missing()} fallback={p.e}>
      <img class="emoji" src={`/emoji/${emojiFile(p.e)}.svg`} alt={p.e} draggable={false} onError={() => setMissing(true)} />
    </Show>
  );
}

/** Plain text with its emoji replaced by pictures (alt keeps copy-paste intact). */
export const rich = (text: string) => text.split(EMOJI_RE).map((s, i) => (i % 2 && isArt(s) ? <Emoji e={s} /> : s));

/** Native open only on a deliberate activation. A drag, hold or selection
 * must not escape into the browser or navigate the WebView itself. */
export function followWebLink(event: MouseEvent, url: string) {
  event.preventDefault();
  const target = event.currentTarget as Element;
  if (event.shiftKey || target.closest(".selecting")) return;
  event.stopPropagation();
  if (event.button > 1 || (window.getSelection()?.toString() ?? "").length) return;
  void invoke("open_link", { url }).catch(() => toast("Не удалось открыть ссылку. Проверьте браузер по умолчанию."));
}

export const richLinks = (text: string, renderText: (s: string) => JSX.Element = rich) =>
  splitLinks(text).map((part) => {
    if (!part.url) return renderText(part.text);
    const url = part.url;
    return <a class="ext" href={url} rel="noopener noreferrer" draggable={false}
      onClick={(e) => followWebLink(e, url)} onAuxClick={(e) => followWebLink(e, url)}>{part.text}</a>;
  });

const visibleEmoji =new WeakMap<Element, () => void>();
const emojiObserver = new IntersectionObserver((entries) => {
  for (const entry of entries) {
    if (!entry.isIntersecting) continue;
    emojiObserver.unobserve(entry.target);
    visibleEmoji.get(entry.target)?.();
    visibleEmoji.delete(entry.target);
  }
}, { threshold: 0.25 });

export function LargeEmoji(p: { text: string; canReplay: () => boolean }) {
  const [take, setTake] = createSignal(1);
  const [playing, setPlaying] = createSignal(false);
  const kind = () => {
    const parts = p.text.split(EMOJI_RE);
    if (parts.length > 3) return "party";
    const base = emojiFile(parts[1] ?? "");
    if (/^(2764|2665|1f49[3-9a-f]|1f5a4|1f90[def]|1f9e1|1f60[de8]|1f970)$/.test(base)) return "heart";
    if (/^(1f44[bdef]|1f64c)(-|$)/.test(base)) return "wave";
    if (/^(1f389|1f38a|1f973|1f386|1f387)$/.test(base)) return "party";
    if (/^(1f525|2728|2b50|1f31f|26a1)$/.test(base)) return "spark";
    return "bounce";
  };
  let anchor!: HTMLSpanElement;
  const play = () => {
    if (!motionEnabled()) return;
    setTake((i) => i + 1);
    setPlaying(true);
  };
  onMount(() => {
    if (!motionEnabled()) return;
    visibleEmoji.set(anchor, () => {
      if (take() === 1) play();
    });
    emojiObserver.observe(anchor);
    onCleanup(() => {
      emojiObserver.unobserve(anchor);
      visibleEmoji.delete(anchor);
    });
  });
  createEffect(() => { if (!motionEnabled()) setPlaying(false); });
  return (
    <span ref={anchor} class="large-emoji" data-kind={kind()}
      role={motionEnabled() ? "button" : undefined} tabIndex={motionEnabled() ? 0 : undefined}
      aria-label={motionEnabled() ? `${p.text} · Повторить анимацию` : undefined}
      onMouseDown={(e) => { if (e.button === 0 && motionEnabled() && p.canReplay()) e.preventDefault(); }}
      onClick={(e) => { if (!e.shiftKey && p.canReplay()) play(); }}
      onKeyDown={(e) => {
        if ((e.key !== "Enter" && e.key !== " ") || e.repeat || !motionEnabled() || !p.canReplay()) return;
        e.preventDefault();
        play();
      }}>
      <Show when={take()} keyed>
        {(id) => (
          <span class="large-emoji-frame" classList={{ playing: playing() }} data-take={id}>
            <span class="large-emoji-art" onAnimationEnd={() => setPlaying(false)}>{rich(p.text)}</span>
            <Show when={playing()}>
              <svg class="large-emoji-effect" viewBox="0 0 100 100" aria-hidden="true">
                <Switch>
                  <Match when={kind() === "heart"}>
                    <path fill="#f36a8d" d="M11 26c-7-5 0-13 5-8 4-6 11-1 8 4-2 4-7 6-8 7zM76 16c-4-4 1-9 5-6 3-4 8 0 5 4-1 2-4 4-6 5z" />
                    <circle cx="88" cy="69" r="3" fill="#ffd38b" />
                  </Match>
                  <Match when={kind() === "party"}>
                    <path fill="none" stroke="#ee8067" stroke-width="4" stroke-linecap="round" d="m13 53-5-4m15-32 3-7m67 43 5-4" />
                    <path fill="#68c8b2" d="m77 12 7 2-2 7-7-2zM8 72l5-4 4 5-5 4z" />
                    <path fill="#ffbe56" d="m91 30 4 7-8-1zM32 87l4 7-8-2z" />
                  </Match>
                  <Match when={kind() === "wave"}>
                    <path fill="none" stroke="#7da8ee" stroke-width="3" stroke-linecap="round" d="M9 38l6-8m-9-4 7-8m70-3 6 4m-3-14 7 7" />
                  </Match>
                  <Match when={true}>
                    <path fill="#ffc56b" d="M14 22l2 6 6 2-6 2-2 6-2-6-6-2 6-2zM81 10l2 5 5 2-5 2-2 5-2-5-5-2 5-2z" />
                    <circle cx="92" cy="60" r="3" fill="#8dd7ec" />
                  </Match>
                </Switch>
              </svg>
            </Show>
          </span>
        )}
      </Show>
    </span>
  );
}
