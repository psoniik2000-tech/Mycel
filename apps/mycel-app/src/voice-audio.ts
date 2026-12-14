// MediaRecorder WebM may have no duration/cues. A local, indexed PCM blob is only
// needed on the first seek of an unseekable note, never on receipt or download.
export function waveBlob(samples: Float32Array, hz: number) {
  const data = new ArrayBuffer(44 + samples.length * 2);
  const view = new DataView(data);
  const tag = (at: number, name: string) => {
    for (let i = 0; i < name.length; ++i) view.setUint8(at + i, name.charCodeAt(i));
  };
  tag(0, "RIFF");
  view.setUint32(4, data.byteLength - 8, true);
  tag(8, "WAVEfmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, hz, true);
  view.setUint32(28, hz * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  tag(36, "data");
  view.setUint32(40, data.byteLength - 44, true);
  for (let i = 0; i < samples.length; ++i) {
    view.setInt16(44 + i * 2, Math.max(-1, Math.min(1, samples[i])) * 32767, true);
  }
  return new Blob([data], { type: "audio/wav" });
}

/** Seek jumps change currentTime without adding a played range. Count only actual playback. */
export function didPlay(audio: HTMLAudioElement, durationMs: number) {
  if (audio.seeking || audio.muted || !audio.volume) return false;
  const ranges = audio.played;
  let seconds = 0;
  for (let i = 0; i < ranges.length; i++) seconds += ranges.end(i) - ranges.start(i);
  // Exclude a stray tap / jump to the end. Very short clips need half their length.
  return seconds >= (durationMs > 0 ? Math.min(0.45, durationMs / 2000) : 0.45);
}
