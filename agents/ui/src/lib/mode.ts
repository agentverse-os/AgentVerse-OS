// One installed app, two modes: "Agents" here at /agents/ and the Desktop at "/". The choice lives on the device
// (localStorage, the same key in both apps); the installed app reads it when it starts — index.html here and in desktop.
export const MODE_KEY = 'cloudos.app.mode';

/** Switches the app to the Desktop mode: remembers the choice and replaces this page — a mode is not a step in the history,
 *  "back" must not bounce between the two. */
export function toDesktopMode() {
  try { localStorage.setItem(MODE_KEY, 'desktop'); } catch {}
  location.replace('/');
}

/** A launch of the app while it is open (the manifest says launch_handler: focus-existing) brings this window forward
 *  without navigating it and hands the address of the launch to the page: the plain start then shows the app as it is,
 *  and a shortcut still has to get to its place — `handle` decides. The browser reports the launch that opened this very
 *  page too (and repeats it after a reload); the page is already where that one led, so whatever arrives in the first
 *  second is left alone. */
export function watchLaunches(handle: (url: URL) => void) {
  const q = (window as unknown as { launchQueue?: { setConsumer(f: (p: { targetURL?: string }) => void): void } }).launchQueue;
  if (!q?.setConsumer) return;
  const armed = performance.now() + 1000;
  q.setConsumer((p) => {
    if (performance.now() < armed || !p?.targetURL) return;
    try { const u = new URL(p.targetURL); if (u.origin === location.origin) handle(u); } catch {}
  });
}
