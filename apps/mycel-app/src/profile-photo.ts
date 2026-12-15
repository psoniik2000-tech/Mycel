import { invoke } from "@tauri-apps/api/core";
import { createEffect, createSignal, onCleanup } from "solid-js";

export const MAX_PHOTO_BYTES = 8 * 1024 * 1024;
const MAX_THUMB_BYTES = 18 * 1024;

function thumbBytes(value: ArrayBuffer): Uint8Array<ArrayBuffer> {
  const bytes = new Uint8Array(value);
  if (bytes.length < 16 || bytes.length > MAX_THUMB_BYTES ||
    String.fromCharCode(...bytes.subarray(0, 4)) !== "RIFF" ||
    String.fromCharCode(...bytes.subarray(8, 12)) !== "WEBP")
    throw "Не удалось прочитать фото профиля";
  return bytes;
}

export async function chooseProfilePhoto(file: File, space: string): Promise<Uint8Array<ArrayBuffer>> {
  if (!file.size || file.size > MAX_PHOTO_BYTES) throw "Выберите изображение до 8 МБ";
  return thumbBytes(await invoke<ArrayBuffer>("prepare_avatar", await file.arrayBuffer(), { headers: { space } }));
}

export const photoUrl = (bytes: Uint8Array<ArrayBuffer>) =>
  URL.createObjectURL(new Blob([bytes], { type: "image/webp" }));

// Share one download and one Blob URL among all visible instances of the same
// avatar. There is no permanent cache, plaintext localStorage, or remote URL.
type Entry = { refs: number; src: string; load: Promise<string> };
const loading = new Map<string, Entry>();
export function useProfilePhoto(space: () => string, member: () => string, revision: () => string | null | undefined) {
  const [src, setSrc] = createSignal("");
  createEffect(() => {
    const rev = revision(), id = member(), scope = space();
    setSrc("");
    if (!scope || !/^[0-9a-f]{8}$/.test(id) || !rev || !/^[0-9a-f]{64}$/.test(rev)) return;
    const key = `${scope}/${id}/${rev}`;
    let entry = loading.get(key);
    if (!entry) {
      const created: Entry = { refs: 0, src: "", load: Promise.resolve("") };
      created.load = invoke<ArrayBuffer>("profile_avatar", { space: scope, member: id, revision: rev })
        .then((data) => {
          if (!created.refs) return "";
          return created.src = photoUrl(thumbBytes(data));
        }).catch(() => "");
      loading.set(key, created);
      entry = created;
    }
    const view = entry;
    view.refs++;
    let disposed = false;
    void view.load.then((url) => { if (!disposed) setSrc(url); });
    onCleanup(() => {
      disposed = true;
      if (--view.refs === 0) {
        loading.delete(key);
        if (view.src) URL.revokeObjectURL(view.src);
      }
    });
  });
  return src;
}
