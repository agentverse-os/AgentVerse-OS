// Pictures and files a message carries (cut out of SimpleChat.svelte for the rooms): a photo made smaller, a file read into base64.

/** `data` — base64 without its head; `url` — a picture to be looked at here (`URL.createObjectURL`: whoever puts the file away revokes it), '' — no picture */
export type Attachment = { name: string; mime: string; data: string; url: string };

/** A photo is reduced before upload: a phone shot of 3–6 MB is slow to send and is sent again with every later turn,
 *  while vision models scale an image down to about two thousand pixels anyway. Small images go as they are; a
 *  format the browser cannot decode (HEIC outside Safari) too. */
export async function shrinkImage(f: File): Promise<File> {
  if (!f.type.startsWith('image/') || f.type === 'image/gif' || f.type === 'image/svg+xml') return f;
  try {
    const bmp = await createImageBitmap(f, { imageOrientation: 'from-image' });
    const scale = Math.min(1, 2048 / Math.max(bmp.width, bmp.height));
    if (scale === 1 && f.size <= 1024 * 1024) { bmp.close(); return f; }
    const draw = (white: boolean) => { const c = document.createElement('canvas'); c.width = Math.round(bmp.width * scale); c.height = Math.round(bmp.height * scale); const g = c.getContext('2d')!; if (white) { g.fillStyle = '#fff'; g.fillRect(0, 0, c.width, c.height); } g.drawImage(bmp, 0, 0, c.width, c.height); return c; };
    const blobOf = (c: HTMLCanvasElement, type: string) => new Promise<Blob | null>(res => c.toBlob(res, type, 0.85));
    // a screenshot or a drawing stays PNG while that is small; a photo (and a heavy PNG) becomes JPEG on white
    let blob = f.type === 'image/png' ? await blobOf(draw(false), 'image/png') : null;
    if (!blob || blob.size > 1024 * 1024) blob = await blobOf(draw(true), 'image/jpeg');
    bmp.close();
    if (!blob || blob.size >= f.size) return f;
    return new File([blob], (f.name || 'image').replace(/\.[^.]+$/, '') + (blob.type === 'image/png' ? '.png' : '.jpg'), { type: blob.type });
  } catch { return f; }
}
/** The file as a message carries it: read whole, a picture with the address it is shown by */
export async function readFile(f: File): Promise<Attachment> {
  const data = await new Promise<string>((res, rej) => { const r = new FileReader(); r.onload = () => res(String(r.result).split(',')[1] ?? ''); r.onerror = () => rej(r.error); r.readAsDataURL(f); });
  return { name: f.name || 'image.png', mime: f.type || 'application/octet-stream', data, url: f.type.startsWith('image/') ? URL.createObjectURL(f) : '' };
}
/** Whether a model of the simple chat can read a file: a picture, a PDF, or a text — no NUL in its beginning and no more than a few broken characters there. The
 *  service refuses the rest by the same rule (agents simplechat.rs `is_text`) */
export async function modelReads(f: File): Promise<boolean> {
  if (f.type.startsWith('image/') || f.type === 'application/pdf' || /\.pdf$/i.test(f.name)) return true;
  const head = new Uint8Array(await f.slice(0, 64 * 1024).arrayBuffer()); if (head.includes(0)) return false;
  // (a letter the end of the look falls into is waited for, not broken)
  const s = new TextDecoder().decode(head, { stream: true }); const broken = s.split('\uFFFD').length - 1;
  return broken <= 5 || broken * 20 <= s.length;
}
/** The kinds of a picture every engine takes */
const TAKEN = /^image\/(png|jpeg|gif|webp)$/;
/** A picture to be sent: made smaller, and of a kind every engine takes — another one the browser can read becomes a JPEG on white; null — it is no picture, or nobody here can read it */
export async function pictureOf(f: File): Promise<File | null> {
  const s = await shrinkImage(f); if (TAKEN.test(s.type)) return s; if (!s.type.startsWith('image/')) return null;
  try {
    const bmp = await createImageBitmap(s), c = document.createElement('canvas'); c.width = bmp.width; c.height = bmp.height; const g = c.getContext('2d')!; g.fillStyle = '#fff'; g.fillRect(0, 0, c.width, c.height); g.drawImage(bmp, 0, 0); bmp.close();
    const blob = await new Promise<Blob | null>((res) => c.toBlob(res, 'image/jpeg', 0.85)); return blob && new File([blob], `${(s.name || 'image').replace(/\.[^.]+$/, '')}.jpg`, { type: 'image/jpeg' });
  } catch { return null; }
}
/** What picture these bytes are, by the first of them, as the service looks at them, whatever the name says; '' — none of the four kinds that are drawn in place. (It fails when the file cannot be read) */
export async function kindOf(f: Blob): Promise<string> {
  const s = String.fromCharCode(...new Uint8Array(await f.slice(0, 12).arrayBuffer()));
  return s.startsWith('\x89PNG\r\n\x1a\n') ? 'image/png' : s.startsWith('\xff\xd8\xff') ? 'image/jpeg' : /^GIF8[79]a/.test(s) ? 'image/gif' : /^RIFF[^]{4}WEBP/.test(s) ? 'image/webp' : '';
}
