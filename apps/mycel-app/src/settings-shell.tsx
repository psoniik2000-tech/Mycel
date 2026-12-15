import { createEffect, onCleanup, onMount, Show, type JSX } from "solid-js";
import { ArrowLeft, X } from "lucide-solid";
import { useBack } from "./viewer";

/** Settings is a single centered overlay, not a chat tab or a second native window. */
export function SettingsShell(p: {
  page: string;
  android: boolean;
  back: () => void;
  close: () => void;
  children: JSX.Element;
}) {
  let title!: HTMLHeadingElement;
  let scrolling!: HTMLDivElement;
  const close = p.android ? useBack(p.close, () => {
    if (!p.page) return false;
    p.back();
    return true;
  }) : p.close;
  const keys = (event: KeyboardEvent) => {
    const dialog = event.currentTarget as HTMLElement;
    // A confirm dialog inside settings owns Escape; don't discard it or the
    // settings form behind it without an explicit choice.
    if (dialog.querySelector(".modal")) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
    } else if (event.key === "Tab") {
      const targets = [...dialog.querySelectorAll<HTMLElement>(
        'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex="0"]',
      )].filter((node) => !node.closest("[inert]") && node.getClientRects().length > 0);
      const first = targets[0], last = targets.at(-1);
      if (event.shiftKey && (document.activeElement === first || document.activeElement === title)) {
        event.preventDefault();
        last?.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
      }
    }
  };
  onMount(() => {
    createEffect(() => {
      void p.page;
      const frame = requestAnimationFrame(() => {
        scrolling.scrollTop = 0;
        title.focus({ preventScroll: true });
      });
      onCleanup(() => cancelAnimationFrame(frame));
    });
  });
  return (
    <div class="settings-shade" onClick={(e) => e.target === e.currentTarget && close()}>
      <section class="settings-dialog" role="dialog" aria-modal="true" aria-labelledby="settings-title" onKeyDown={keys}>
        <header class="settings-head">
          <Show when={p.page} fallback={<i class="settings-head-spacer" aria-hidden="true" />}>
            <button type="button" class="icon" onClick={p.back} aria-label="К разделам настроек"><ArrowLeft size={22} /></button>
          </Show>
          <h2 id="settings-title" ref={title} tabindex="-1">{p.page || "Настройки"}</h2>
          <button type="button" class="icon" onClick={close} aria-label="Закрыть настройки" title="Закрыть настройки"><X size={22} /></button>
        </header>
        <div class="settings-scroll" ref={scrolling}>{p.children}</div>
      </section>
    </div>
  );
}
