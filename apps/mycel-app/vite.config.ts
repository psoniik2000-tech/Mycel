import { cpSync } from "node:fs";
import { defineConfig } from "vite";
import { readFileSync, readdirSync } from "node:fs";
cpSync("app-icon.svg","public/app-icon.svg");
function sprite() {
  const sources = readdirSync("ui/src").filter(f=>f.endsWith(".rs")).map(f=>readFileSync("ui/src/"+f,"utf8")).join("\n");
  const names = new Set([...sources.matchAll(/"([a-z0-9-]+)"/g)].map(m=>m[1]));
  return readdirSync("node_modules/lucide-static/icons").filter(f=>names.has(f.slice(0,-4))).map(f=>{
    const svg=readFileSync("node_modules/lucide-static/icons/"+f,"utf8");
    return '<symbol viewBox="0 0 24 24" id="i-'+f.slice(0,-4)+'">'+svg.slice(svg.indexOf(">",svg.indexOf("<svg"))+1,svg.lastIndexOf("</svg>"))+'</symbol>';
  }).join("");
}

// Emoji pictures ship inside the app (it works offline): Twemoji SVGs, served as /emoji/*.svg.
cpSync("node_modules/@twemoji/svg", "public/emoji", { recursive: true, filter: (f) => !f.endsWith(".json") });

export default defineConfig({
  plugins: [{name:"icons", transformIndexHtml(html){return html.replace("<!--icons-->",sprite())}}],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
});
