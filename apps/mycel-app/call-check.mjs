// node call-check.mjs — exercise the actual call engine without Tauri, audio hardware or a clock.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import ts from "typescript";

const settle = () => new Promise(setImmediate);
let now = 0, id = 0;
const timers = new Map();
const later = (fn, delay) => (timers.set(++id, { fn, at: now + delay }), id);
const advance = async (ms) => {
  const end = now + ms;
  for (;;) {
    const timer = [...timers.entries()].sort((a, b) => a[1].at - b[1].at)[0];
    if (!timer || timer[1].at > end) break;
    timers.delete(timer[0]);
    now = timer[1].at;
    timer[1].fn();
    await settle();
  }
  now = end;
};
class Track extends EventTarget {
  readyState = "live"; muted = false;
  stop() { this.readyState = "ended"; this.read?.({ done: true }); }
  end() { this.stop(); this.dispatchEvent(new Event("ended")); }
  mute(v) { this.muted = v; this.dispatchEvent(new Event(v ? "mute" : "unmute")); }
  async frame() { this.read({ value: { close() {} } }); await settle(); }
}
class Stream {
  tracks = [];
  addTrack(t) { this.tracks.push(t); }
  removeTrack(t) { this.tracks = this.tracks.filter((track) => track !== t); }
  getAudioTracks() { return this.tracks; }
  getTracks() { return this.tracks; }
  getVideoTracks() { return []; }
}
const stream = () => { const s = new Stream(); s.addTrack(new Track()); return s; };
let audioElement, encoder, decoder, plays = 0, decoderCount = 0;
class Context extends EventTarget {
  state = "running"; currentTime = 0; destination = {};
  async suspend() { this.state = "suspended"; }
  async resume() { this.state = "running"; }
  async close() { this.state = "closed"; this.dispatchEvent(new Event("statechange")); }
  async setSinkId(id) { if (id === "missing") throw new Error(); this.sinkId = id; }
  createGain() {
    return {
      gain: { setValueAtTime() {}, linearRampToValueAtTime() {}, cancelScheduledValues() {} },
      connect(t) { return this.connected = t; }, disconnect() { this.connected = null; },
    };
  }
  createMediaStreamSource() { return this.createGain(); }
  createMediaStreamDestination() { return { stream: stream() }; }
  createAnalyser() { return { getFloatTimeDomainData(a) { a.fill(.4); } }; }
  createBuffer() { return { duration: .02, getChannelData() {} }; }
  createBufferSource() { return { connect() {}, start() { plays++; } }; }
}
class Codec {
  state = "unconfigured"; encodeQueueSize = 0; decodeQueueSize = 0;
  constructor(options) { this.options = options; }
  configure() { this.state = "configured"; }
  close() { this.state = "closed"; }
  fail() { this.close(); this.options.error(new Error()); }
}
class Encoder extends Codec {
  constructor(o) { super(o); encoder = this; }
  encode() { this.options.output({ byteLength: 1, copyTo(b) { b[0] = 23; } }); }
}
class Decoder extends Codec {
  constructor(o) { super(o); decoder = this; decoderCount++; }
  decode(chunk) { this.options.output({ timestamp: chunk.timestamp, copyTo() {}, close() {} }); }
}
const devices = new EventTarget(), api = {}, sent = [], inputs = [];
let get = async () => stream(), channel;
devices.getUserMedia = async ({ audio }) => { inputs.push(audio.deviceId?.exact); return get(); };
const core = {
  Channel: class {},
  async invoke(cmd, args, options) {
    if (cmd === "call_listen") channel = args.ch;
    if (cmd === "call_send") {
      assert.equal(options.headers["call-id"], "session1");
      sent.push(new DataView(args.buffer).getUint32(0));
    }
    if (cmd === "call_stats") return [];
  },
};
const source = readFileSync(new URL("./src/call.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } });
runInNewContext(outputText, {
  exports: api, require: (s) => s === "@tauri-apps/api/core" ? core : {},
  navigator: { userAgent: "test", mediaDevices: devices }, localStorage: { getItem: () => '{"mic":"usb","ns":"off"}' },
  document: Object.assign(new EventTarget(), { createElement: () => ({}) }),
  window: { setTimeout: later, setInterval: () => 0 }, performance: { now: () => now }, clearTimeout: (i) => timers.delete(i),
  clearInterval() {}, addEventListener() {}, removeEventListener() {}, DOMException, console,
  AudioContext: Context, MediaStream: Stream, AudioEncoder: Encoder, AudioDecoder: Decoder,
  EncodedAudioChunk: class { constructor(c) { Object.assign(this, c); } },
  Audio: class {
    constructor() { audioElement = this; }
    async setSinkId(id) { this.id = id; }
    async play() { this.playing = true; }
    pause() { this.playing = false; }
  },
  MediaStreamTrackProcessor: class {
    constructor({ track }) { this.readable = { getReader: () => ({ read: () => new Promise((ok) => { track.read = ok; }) }) }; }
  },
});
const voice = api.loadVoice(), ctx = new Context();
let warning, tiles;
const out = api.speakers(ctx, voice, (s) => { warning = s; });
await out.select("headset");
assert.equal(ctx.sinkId, "headset");
await out.select("missing");
assert.equal(ctx.sinkId, "");
assert.match(warning, /по умолчанию/);
out.close();
ctx.setSinkId = undefined;
const legacy = api.speakers(ctx, voice);
await legacy.select("headset");
assert.equal(audioElement.id, "headset");
assert.ok(audioElement.playing);
legacy.close();
assert.equal(audioElement.playing, false);

let finishOpen;
const mic = new api.Mic(ctx);
get = () => new Promise((ok) => { finishOpen = ok; });
const opening = mic.open(voice), pending = stream();
mic.close();
finishOpen(pending);
await opening;
assert.equal(pending.tracks[0].readyState, "ended", "late permission cannot reopen a closed mic");
assert.equal(inputs.at(-1), "usb", "saved device is an exact constraint");

get = async () => { throw new DOMException("denied", "NotAllowedError"); };
const call = new api.CallMedia((p) => { tiles = p; });
await call.start(false, "s");
await settle();
assert.match(call.micErr, /доступа/);
assert.equal(timers.size, 0, "no permission prompt loop");
const packet = (seq, n) => {
  const b = new ArrayBuffer(20), v = new DataView(b);
  v.setUint32(1, 0x11223344);
  v.setBigUint64(5, seq);
  v.setUint32(13, n);
  v.setUint16(17, 1);
  channel.onmessage(b);
};
packet(100n, 63);
assert.equal(plays, 1, "receive-only with no microphone");
packet(99n, 62);
assert.equal(plays, 1, "late packet");
decoder.fail();
assert.ok(tiles[0].audioErr());
packet(101n, 64);
assert.equal(tiles[0].audioErr(), "");
assert.equal(decoderCount, 2, "reopened decoder");
packet(102n, 0);
packet(101n, 64);
packet(103n, 1);
assert.equal(plays, 4, "restart skips delayed frames from the old counter");
packet(1n << 54n, 0);
packet(104n, 2);
assert.equal(plays, 5, "old session cannot switch the receiver back");
call.drop("11223344");
let raw;
get = async () => { const s = stream(); raw = s.tracks[0]; return s; };
devices.dispatchEvent(new Event("devicechange"));
await advance(350);
assert.equal(call.micErr, "");
const local = call.local.getAudioTracks()[0];
await local.frame();
assert.equal(sent.length, 0, "no network sends while alone");
call.setParticipants(true);
await local.frame();
assert.equal(sent.length, 0, "cannot send before the call is bound");
call.bind("session1");
call.bind("session2");
await local.frame();
assert.deepEqual(sent, [0], "first frame on accept");
encoder.fail();
await advance(500);
await local.frame();
assert.deepEqual(sent, [0, 1], "reopened encoder preserves sequence");
assert.equal(call.micErr, "");
const first = raw;
raw.mute(true);
await advance(600);
raw.mute(false);
await advance(1500);
assert.equal(raw, first, "short Bluetooth handover");
raw.mute(true);
await advance(2000);
assert.notEqual(raw, first, "sustained mute");
const prior = raw;
raw.end();
await advance(500);
assert.notEqual(raw, prior, "ended microphone reopens");
get = async () => { throw new DOMException("missing", "NotFoundError"); };
const before = inputs.length;
raw.end();
await advance(60000);
assert.equal(inputs.length - before, 6, "bounded recovery");
assert.match(call.micErr, /не найден/);
call.stop();
await settle();
assert.equal(timers.size, 0);
assert.equal(local.readyState, "ended");
console.log("PASS: audio devices, recovery, receive-only, idle transmission, codecs and late packets");
