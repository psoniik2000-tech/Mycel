import { Accessor, createEffect, createSignal, on, onCleanup, untrack } from "solid-js";

const preference = "mycel.animations";
const reduced = matchMedia("(prefers-reduced-motion: reduce)");
const [animations, setAnimations] = createSignal(localStorage.getItem(preference) !== "off");
const [systemReduced, setSystemReduced] = createSignal(reduced.matches);

export { animations };
export const motionEnabled = () => animations() && !systemReduced();

function applyMotion() {
  document.documentElement.dataset.motion = motionEnabled() ? "on" : "off";
}

export function saveAnimations(enabled: boolean) {
  setAnimations(enabled);
  applyMotion();
  localStorage.setItem(preference, enabled ? "on" : "off");
}

reduced.addEventListener("change", (e) => {
  setSystemReduced(e.matches);
  applyMotion();
});
applyMotion();

/** Keeps the last value of `when` for `ms` after it is cleared, so the content can play its `.leaving` animation. */
export function lingering<T>(when: Accessor<T>, ms = 140) {
  const [shown, setShown] = createSignal<T>(when());
  const [leaving, setLeaving] = createSignal(false);
  let timer: number | undefined;
  const settle = (v: T) => (setShown(() => v), setLeaving(false));
  createEffect(on(when, (v) => {
    clearTimeout(timer);
    if (v !== undefined && v !== null && v !== false) settle(v);
    else if (!untrack(motionEnabled) || untrack(shown) == null || untrack(shown) === false) settle(v);
    else (setLeaving(true), (timer = window.setTimeout(() => settle(v), ms)));
  }, { defer: true }));
  onCleanup(() => clearTimeout(timer));
  return [shown, leaving] as const;
}
