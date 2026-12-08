import type { RecordingMode } from "@offrecord/protocol";

const VIDEO_TYPES = [
  "video/mp4;codecs=avc1.42E01F,mp4a.40.2",
  "video/mp4;codecs=avc1,mp4a.40.2",
  "video/webm;codecs=vp9,opus",
  "video/webm;codecs=vp8,opus",
  "video/webm",
];

const AUDIO_TYPES = ["audio/mp4;codecs=mp4a.40.2", "audio/webm;codecs=opus", "audio/webm"];

/** First container/codec combination this browser can record. */
export function pickMimeType(
  mode: RecordingMode,
  isSupported: (t: string) => boolean = (t) => MediaRecorder.isTypeSupported(t),
): string {
  const list = mode === "video" ? VIDEO_TYPES : AUDIO_TYPES;
  const found = list.find(isSupported);
  if (!found) throw new Error(`This browser cannot record ${mode}.`);
  return found;
}

/** Base64 of a Blob without building a giant string in JS. */
export function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error);
    reader.onload = () => {
      // `data:<type>;base64,<data>`. The type can hold commas itself
      // (`video/mp4;codecs=avc1.42E01F,mp4a.40.2`); the data never does.
      const url = String(reader.result);
      resolve(url.slice(url.lastIndexOf(",") + 1));
    };
    reader.readAsDataURL(blob);
  });
}

export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(h ? 2 : 1, "0");
  const ss = String(s).padStart(2, "0");
  return h ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

export const LANGUAGES: [code: string, label: string][] = [
  ["auto", "Auto-detect"],
  ["en", "English"],
  ["ru", "Russian"],
  ["uk", "Ukrainian"],
  ["es", "Spanish"],
  ["de", "German"],
  ["fr", "French"],
  ["pt", "Portuguese"],
  ["it", "Italian"],
  ["pl", "Polish"],
  ["tr", "Turkish"],
  ["nl", "Dutch"],
  ["zh", "Chinese"],
  ["ja", "Japanese"],
  ["ko", "Korean"],
  ["ar", "Arabic"],
  ["hi", "Hindi"],
];
