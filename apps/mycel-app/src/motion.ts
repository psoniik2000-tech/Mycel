import { createSignal } from "solid-js";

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
