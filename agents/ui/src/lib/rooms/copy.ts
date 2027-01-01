/** Puts a text into the clipboard; where the browser has no clipboard for the page (no https), by a field that is not seen (as the simple chat does) */
export async function copyText(value: string): Promise<void> {
  try { await navigator.clipboard.writeText(value); }
  catch { const el = document.createElement('textarea'); el.value = value; el.style.position = 'fixed'; el.style.opacity = '0'; document.body.appendChild(el); el.select(); try { document.execCommand('copy'); } finally { el.remove(); } }
}
