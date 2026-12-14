/** Only an authentication failure belongs on the password screen. */
export function recoveryKind(detail: string) {
  if (detail === "session retired") return "retired";
  if (detail === "no saved password") return "missing";
  if (detail.startsWith("wrong password or corrupt database")) return "password";
  if (detail === "session busy" || /database already open|cannot acquire lock/i.test(detail)) return "busy";
  if (/offline|network|timed? ?out|timeout|dns|unreachable|connection (?:refused|reset|failed)|no route to host/i.test(detail)) return "network";
  return "storage";
}

/** Visibility, focus, pageshow and network restoration frequently arrive together. */
export function singleFlight(run: () => Promise<void>) {
  let pending: Promise<void> | undefined;
  return () => pending ??= Promise.resolve().then(run).finally(() => { pending = undefined; });
}
