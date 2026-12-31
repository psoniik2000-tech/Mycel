// Run with Node 24: node voice-check.mjs. No network, microphone, user files or devices.
import assert from "node:assert/strict";
import { didPlay, waveBlob } from "./src/voice-audio.ts";

function played(ranges, options = {}, durationMs = 10000) {
  return didPlay({
    currentTime: 10, volume: 1, muted: false, seeking: false,
    played: { length: ranges.length, start: (i) => ranges[i][0], end: (i) => ranges[i][1] },
    ...options,
  }, durationMs);
}
assert.equal(played([]), false, "a jump to the end does not count");
assert.equal(played([[0, .1]]), false, "stray tap");
assert.equal(played([[0, .23], [8, 8.24]]), true, "audio runs on both sides of a seek");
for (const state of [{ seeking: true }, { muted: true }, { volume: 0 }]) {
  assert.equal(played([[0, 2]], state), false, JSON.stringify(state));
}
assert.equal(played([[0, .085]], {}, 200), false, "short note, less than half");
assert.equal(played([[0, .1]], {}, 200), true, "short note, half");
assert.equal(played([[0, .5]], {}, 0), true, "duration unknown");

const blob = waveBlob(new Float32Array([-2, 0, 2]), 24000);
assert.equal(blob.type, "audio/wav");
const bytes = Buffer.from(await blob.arrayBuffer());
assert.equal(bytes.toString("ascii", 0, 4), "RIFF");
assert.equal(bytes.readUInt32LE(4), bytes.length - 8);
assert.equal(bytes.toString("ascii", 8, 16), "WAVEfmt ");
assert.equal(bytes.readUInt16LE(20), 1); // PCM
assert.equal(bytes.readUInt16LE(22), 1); // mono
assert.equal(bytes.readUInt32LE(24), 24000);
assert.equal(bytes.readUInt32LE(28), 48000);
assert.equal(bytes.readUInt16LE(34), 16);
assert.equal(bytes.toString("ascii", 36, 40), "data");
assert.equal(bytes.readUInt32LE(40), 6);
assert.deepEqual([44, 46, 48].map((i) => bytes.readInt16LE(i)), [-32767, 0, 32767]);
console.log("PASS: 9 playback safeguards, 12 PCM/WAV checks");
