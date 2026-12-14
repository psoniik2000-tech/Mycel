// Node 24, no browser, network, device or user data. Also see Rust session tests.
import assert from "node:assert/strict";
import { recoveryKind, singleFlight } from "./src/recovery.ts";
import { splitLinks, webLink } from "./src/web-links.ts";

const reported = "database error: Database already open. Cannot acquire lock.: Database already open. Cannot acquire lock.";
const states = [
  [reported, "busy"], ["session busy", "busy"], ["session retired", "retired"],
  ["wrong password or corrupt database: not a database", "password"],
  ["no saved password", "missing"], ["network unreachable", "network"],
  ["connection reset by peer", "network"], ["DNS timeout", "network"],
  ["storage failure", "storage"], ["not enough disk space", "storage"],
];
for (const [detail, kind] of states) assert.equal(recoveryKind(detail), kind, detail);

let n = 0;
const reconnect = singleFlight(async () => {
  if (++n === 1) throw Error("offline");
});
const wave = () => Array.from({ length: 24 }, () => reconnect());
const offline = wave();
assert.ok(offline.every((value) => value === offline[0]));
assert.ok((await Promise.allSettled(offline)).every((value) => value.status === "rejected"));
assert.equal(n, 1, "parallel events shared one offline attempt");
await Promise.all(wave());
assert.equal(n, 2, "retry after offline");
await Promise.all(wave());
assert.equal(n, 3, "a new resume can reconnect after a success");

const text = "Маршрут (HTTPS://example.org/go_(walk)), http://[::1]:8080?q=a@b! И www.example.com.";
const parts = splitLinks(text);
assert.equal(parts.map((part) => part.text).join(""), text);
assert.deepEqual(parts.filter((part) => part.url).map((part) => part.url), [
  "https://example.org/go_(walk)", "http://[::1]:8080/?q=a@b", "https://www.example.com/",
]);
assert.equal(webLink("https://пример.рф/да"), "https://xn--e1afmkfd.xn--p1ai/%D0%B4%D0%B0");
assert.equal(webLink("https://example.org/a#https://example.com"), "https://example.org/a#https://example.com");
const unsafe = [
  "file:///etc/example", "javascript:alert(3)", "data:text/html,sample",
  "intent://example", "http://", "https:///no-host", "http://?query",
  "https://example.org/%zz", "https://example.org/unfinished%", "https://not..a.host", "https://.",
  "mailto:test@example.org", "mycel://join/x", "https://example.org\\@other.test",
  "https://@evil.example", "https://name:secret@evil.example", "https://site.org:99999",
  "https://site.org/\u202efile", "https://site.org/\x01name", "https://site.org/" + "x".repeat(8200),
];
for (const candidate of unsafe) {
  assert.equal(webLink(candidate), undefined, candidate.slice(0, 50));
  assert.ok(splitLinks(candidate).every((part) => !part.url), candidate.slice(0, 50));
}
for (const candidate of ["http://exa mple.org", "https://line\nbreak"]) {
  assert.equal(webLink(candidate), undefined);
}
for (const candidate of ["name@www.example.org", "badhttps://somewhere", "javascript:https://example.org", "www.x"]) {
  assert.ok(splitLinks(candidate).every((part) => !part.url), candidate);
}
console.log("PASS: recovery classification, 3 waves of 24 concurrent calls, URL normalization and safe link boundaries");
