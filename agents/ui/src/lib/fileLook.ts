// What a file is called and what mark it has, wherever it stands: in the field of a room and of a chat, on its way, in a feed, under an answer.
import type { Action } from 'svelte/action';
import type { TransitionConfig } from 'svelte/transition';
import { locale, t } from './i18n';
import { fileOf } from './uploads';

const KB = 1024, UNIT: [number, string][] = [[KB ** 3, 'af.gb'], [KB ** 2, 'af.mb'], [KB, 'af.kb'], [1, 'af.b']];
/** "1.4 MB", "640 KB". `over` — of one that is too large: upwards, or the first byte over fifty would be "50 MB, and up to 50 MB
is allowed" */
export function sizeWords(size: number, over = false): string {
  const [by, unit] = UNIT.find(([x]) => size >= x) ?? UNIT[3], x = size / by, n = over && x < 100 ? Math.ceil(x * 10) / 10 : x >= 10 || by <= KB ? Math.round(x) : Math.round(x * 10) / 10;
  // (a megabyte less a hair is no "1,024 KB")
  return n >= KB && by < KB ** 3 ? sizeWords(by * KB) : t(unit, { n: n.toLocaleString(locale()) });
}
const ENDS: [RegExp, string][] = [[/\.(?:mp4|mov|mkv|webm|avi|mp3|m4a|ogg|opus|wav|flac|aac)$/i, 'play'], [/\.(?:zip|7z|rar|tar|gz|tgz|xz|bz2|zst)$/i, 'archive'], [/\.(?:png|jpe?g|gif|webp|heic|heif|avif|svg|bmp|tiff?)$/i, 'image']];
/** The mark of a file, by its kind; by the end of its name where the kind says nothing */
export function iconOf(f: { name: string; mime?: string }): string {
  const mime = f.mime ?? ''; if (/^(?:video|audio)\//.test(mime)) return 'play'; if (/^image\//.test(mime)) return 'image'; if (/zip|compressed|x-tar|x-7z|x-rar|gzip|zstd/.test(mime) && !/openxml|opendocument/.test(mime)) return 'archive';
  return ENDS.find(([re]) => re.test(f.name))?.[1] ?? 'fileText';
}
/** A picture that is on this device alone: its address lives as long as the element does */
export const local: Action<HTMLImageElement, string> = (el, file) => {
  let url = '', gone = false; void fileOf(file).then((b) => { if (b && !gone) el.src = url = URL.createObjectURL(b); }); return { destroy() { gone = true; if (url) URL.revokeObjectURL(url); } };
};

// ---------- a hurried finger presses twice, and what has moved under it meanwhile gets the second press
/** …within so long (ms) */
export const HURRY = 350;
/** What is taken away — `of` says so — keeps its place for a moment; what goes by itself, with its message, goes at once */
export const leaves = (_el: Element, of: () => boolean): TransitionConfig => ({ duration: of() ? HURRY : 0, css: (k) => `opacity: ${k}` });
/** One press — one file: true for the second one. (A tap counts from one each time: the event does not tell) */
const pressed = new Map<string, number>();
export function hurried(what: string): boolean { const now = performance.now(), yes = now - (pressed.get(what) ?? -Infinity) < 900; if (!yes) pressed.set(what, now); return yes; }
