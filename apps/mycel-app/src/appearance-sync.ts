const themes = ["system", "light", "dark", "amoled"] as const;
const accents = ["amber", "blue", "green", "red", "purple", "pink"] as const;
export type Look = { theme: typeof themes[number]; accent: typeof accents[number] };

export function parseLook(value: string | null): Look | undefined {
  const [theme, accent, ...rest] = value?.trim().split(/\s+/) ?? [];
  return !rest.length && themes.includes(theme as Look["theme"]) && accents.includes(accent as Look["accent"])
    ? { theme: theme as Look["theme"], accent: accent as Look["accent"] }
    : undefined;
}
export const lookValue = (look: Look) => `${look.theme} ${look.accent}`;

/**
 * Apply each click immediately; coalesce disk/network changes into the last
 * click. A focus-triggered read can't undo a newer click, even if it resolves
 * out of order. A pending value remains local when its owner is unmounted.
 */
export function appearanceSync(p: {
  apply: (look: Look) => void;
  saveCache: (look: Look, pending: boolean) => void;
  write: (look: Look) => Promise<unknown>;
  read: () => Promise<string | null>;
  delay?: number;
}) {
  let revision = 0, readRev = 0, stopped = false, running = false;
  let pending: Look | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const flush = async () => {
    clearTimeout(timer);
    timer = undefined;
    const value = pending;
    if (running || stopped || !value) return;
    running = true;
    const ticket = revision;
    try {
      await p.write(value);
      if (!stopped && ticket === revision) {
        pending = undefined;
        p.saveCache(value, false);
      }
    } catch {
      // Keep the local preference. A later focus or session will try again.
    } finally {
      running = false;
      if (!stopped && pending && ticket !== revision && timer === undefined) void flush();
    }
  };
  const select = (look: Look) => {
    if (stopped) return;
    revision++;
    pending = look;
    p.apply(look);
    p.saveCache(look, true);
    clearTimeout(timer);
    timer = setTimeout(flush, p.delay ?? 180);
  };
  const pull = async () => {
    if (stopped || running) return;
    if (pending) {
      if (timer === undefined) await flush();
      return;
    }
    const ticket = revision, read = ++readRev;
    try {
      const value = parseLook(await p.read());
      if (!value || stopped || read !== readRev || ticket !== revision) return;
      p.apply(value);
      p.saveCache(value, false);
    } catch {
      // Offline or locked: the last local preference stays applied.
    }
  };
  const dispose = () => {
    stopped = true;
    clearTimeout(timer);
  };
  return { select, pull, dispose };
}
