import { createSignal } from "solid-js";

export const [messageSound, setEnabled] = createSignal(localStorage.getItem("messageSound") !== "off");
export const setMessageSound = (on: boolean) => {
  setEnabled(on);
  localStorage.setItem("messageSound", on ? "on" : "off");
};

let context: AudioContext | undefined;

// Open the audio context within the send gesture, before waiting for the core.
export function prepareSendSound() {
  if (!messageSound()) return;
  try {
    context ??= new AudioContext();
    if (context.state === "suspended") void context.resume().catch(() => {});
  } catch { /* Audio support must not affect sending. */ }
}

export function playSendSound() {
  const ctx = context;
  if (!messageSound() || ctx?.state !== "running") return;
  try {
    const time = ctx.currentTime;
    const note = ctx.createOscillator();
    const level = ctx.createGain();
    note.frequency.setValueAtTime(540, time);
    note.frequency.exponentialRampToValueAtTime(760, time + 0.07);
    level.gain.setValueAtTime(0, time);
    level.gain.linearRampToValueAtTime(0.08, time + 0.009);
    level.gain.exponentialRampToValueAtTime(0.001, time + 0.09);
    note.connect(level).connect(ctx.destination);
    note.start(time);
    note.stop(time + 0.09);
  } catch { /* Sending already succeeded. */ }
}
