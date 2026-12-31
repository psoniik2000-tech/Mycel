type Side = "light" | "dark";

const tile = (size: number, body: string) =>
  `url("data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}">${body}</svg>`)}")`;
const dots = (c: string) => tile(22, `<g fill="${c}"><circle cx="5" cy="5" r="1.6"/><circle cx="16" cy="16" r="1.6"/></g>`);
const hyphae = (c: string) => tile(120,
  `<g fill="none" stroke="${c}" stroke-width="1.4" stroke-linecap="round"><path d="M8 20q22 4 30 24t30 22q16 2 22 18M38 44q2 18-14 28M68 66q4-20 24-28t18-28M92 38l20 12M24 72l-4 24 14 16M60 8q-6 14 8 22"/></g>` +
  `<g fill="${c}"><circle cx="8" cy="20" r="2.5"/><circle cx="90" cy="84" r="2.5"/><circle cx="110" cy="10" r="2.5"/><circle cx="68" cy="30" r="2.5"/><circle cx="34" cy="112" r="2.5"/></g>`);

// [id, name, light, dark]: CSS `background` values.
const WALLS: [string, string, string, string][] = [
  ["", "Стандартные", "var(--chat-bg)", "var(--chat-bg)"],
  ["sage", "Шалфей", "#d5e0cd", "#1a2a1f"],
  ["sky", "Небо", "#cfdfea", "#142739"],
  ["dawn", "Рассвет", "linear-gradient(160deg, #fbe3c0, #f2c4bd 55%, #cdbfe0)", "linear-gradient(160deg, #3d2b17, #3b1c29 55%, #211e45)"],
  ["mint", "Мята", "linear-gradient(160deg, #d9edbf, #a9dcc9 50%, #b4d3ea)", "linear-gradient(160deg, #1d3826, #10363a 50%, #172844)"],
  ["lilac", "Сирень", "linear-gradient(200deg, #e3d4f2, #c8d3f5 50%, #f3d3e4)", "linear-gradient(200deg, #33234e, #1a2750 50%, #3c1b2e)"],
  ["dots", "Точки", `${dots("#8a6a3040")}, #efe6d4`, `${dots("#ffffff2e")}, #15181f`],
  ["mycel", "Грибница", `${hyphae("#2f5d3a38")}, linear-gradient(160deg, #e6ecc9, #c5dfc4)`, `${hyphae("#a8e0b833")}, linear-gradient(160deg, #14241d, #1f1a2e)`],
];

export const css = (side: Side, v: string) => {
  // A photo of the user's own is stored as a data: URL, dimmed under the dark theme.
  if (v.startsWith("data:")) return `${side === "dark" ? "linear-gradient(#0008, #0008), " : ""}url("${v}") center / cover`;
  return (WALLS.find((w) => w[0] === v) ?? WALLS[0])[side === "dark" ? 3 : 2];
};
