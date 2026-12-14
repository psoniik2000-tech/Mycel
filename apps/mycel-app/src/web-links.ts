// Pure URL policy for chat text and optional sender-supplied cards. The native
// command validates again; no raw HTML and no fetch during rendering.
export function webLink(text: string): string | undefined {
  if (!/^https?:\/\/[^/?#]+/i.test(text) || /[\s\\\p{Cc}\u202a-\u202e\u2066-\u2069]/u.test(text)) return;
  if (text.length > 8192 || /%(?![\da-f]{2})/i.test(text) || text.split("://", 2)[1].split(/[/?#]/, 1)[0].includes("@")) return;
  try {
    const url = new URL(text);
    if ((url.protocol === "http:" || url.protocol === "https:") && url.hostname && !url.hostname.startsWith(".") && !url.hostname.includes("..") && !url.username && !url.password && url.href.length <= 8192) return url.href;
  } catch { /* invalid host, port or escape: display as ordinary text */ }
}

type Part = { text: string; url?: string };
const closing = { ")": "(", "]": "[", "}": "{" } as Record<string, string>;

function trimEnd(raw: string) {
  const balance: Record<string, number> = { "(": 0, "[": 0, "{": 0 };
  for (const c of raw) {
    if (c in balance) balance[c]++;
    if (c in closing) balance[closing[c]]--;
  }
  let end = raw.length;
  while (end > 0) {
    const c = raw[end - 1];
    if (/[.,;:!?…»”’'。，！？]/u.test(c)) end--;
    else if (closing[c] && balance[closing[c]] < 0) {
      balance[closing[c]]++;
      end--;
    } else break;
  }
  return raw.slice(0, end);
}

export function splitLinks(text: string): Part[] {
  const parts: Part[] = [];
  let index = 0;
  for (const match of text.matchAll(/(?:https?:\/\/|www\.)[^\s<>"]+/gi)) {
    const start = match.index;
    if (start && /[\p{L}\p{N}_@/:\\]/u.test(text[start - 1])) continue;
    const visible = trimEnd(match[0]);
    const bare = /^www\./i.test(visible);
    if (bare && !/^www\.[^./?#]+\.[^./?#]+/i.test(visible)) continue;
    const url = webLink(bare ? "https://" + visible : visible);
    if (!url) continue;
    if (index < start) parts.push({ text: text.slice(index, start) });
    parts.push({ text: visible, url });
    index = start + visible.length;
  }
  if (index < text.length || !parts.length) parts.push({ text: text.slice(index) });
  return parts;
}
