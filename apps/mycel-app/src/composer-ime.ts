import { createSignal, onCleanup, onMount } from "solid-js";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

// Android owns the state. A request can be declined (e.g. a physical keyboard);
// focus, resize and the return value from showSoftInput are not visibility.
export function useComposerIme(enabled: boolean, editor: () => HTMLTextAreaElement) {
  const [visible, setVisible] = createSignal(false);
  if (enabled) onMount(() => {
    let revision = 0, disposed = false;
    let stop: (() => void) | undefined;
    const refresh = () => {
      if (disposed) return;
      const at = ++revision;
      invoke<boolean>("composer_ime", { show: null }).then((value) => {
        if (!disposed && at === revision) setVisible(value);
      }, () => {});
    };
    listen<boolean>("composer-ime", (event) => {
      ++revision;
      if (!disposed) setVisible(event.payload);
    }).then((unlisten) => {
      if (disposed) return unlisten();
      stop = unlisten;
      refresh();
    }, refresh);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    onCleanup(() => {
      disposed = true;
      stop?.();
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    });
  });
  const request = (show: boolean) => {
    const input = editor();
    if (!enabled || !input?.isConnected || input.disabled || input.readOnly) return;
    const { selectionStart: start, selectionEnd: end, selectionDirection: direction } = input;
    // A WebView tap can re-request the IME after the system hides it. Leave the
    // editor focused and editable, but block that implicit show until the next
    // explicit tap on the field or button. Never disable or replace the editor.
    if (!show) input.inputMode = "none";
    else {
      input.removeAttribute("inputmode");
      if (document.activeElement !== input) input.focus({ preventScroll: true });
      if (document.activeElement !== input) return;
    }
    if (input.selectionStart !== start || input.selectionEnd !== end || input.selectionDirection !== direction)
      input.setSelectionRange(start, end, direction);
    invoke("composer_ime", { show }).catch(() => {
      if (!show && input.isConnected) input.removeAttribute("inputmode");
    });
  };
  const tapField = () => {
    if (enabled && editor().inputMode === "none") request(true);
  };
  return { visible, toggle: () => request(!visible()), tapField };
}
