// What "Agents" keeps of the owner's data on this device, and what goes when the session ends: on "Sign out" (sections/LoginDevices.svelte)
// and on a refusal for want of a session — a session that ended, a device that was disabled: the single way to the login page (api.ts
// `toLoginPage`) — before the page leaves. Never while the login is off: neither happens then, and nothing here runs.
//
// What goes, and what stays (the main address is one origin for "Agents" and the Desktop: both clean-ups take both lists —
// the Desktop's own copy is desktop/src/lib/ownerData.ts):
//   localStorage, "Agents":
//     agents.ws                     the snapshot of the workspaces (projects, conversation titles) for an offline start — goes
//     agents.ui                     the layout (view, canvas grouping, columns, the tabs open) stays; what it names of the
//                                   owner's — the conversation and the cards selected, the groups, the closed ones, the chat
//                                   and the bot selected — goes
//     agents.fold, agents.foldd     which conversations are folded (keyed by workspace and conversation) — go
//     agents.draft.<ws>:<id>[#rid]  the drafts of the composer — go, and the files beside them (agents.draft.cfiles:<ws>:<id>)
//     agents.skills.<id>            the skills chosen in a conversation — go
//     agents.calls.seen             the bots' calls already seen (shared by the tabs) — goes
//     agents.read, agents.read.wait what is new in which chat, and what was read without a network — go; agents.device, the number
//                                   this browser has made up for itself, says nothing of the owner — stays
//     cloudos.agents.tab.<ws>:<id>, cloudos.agents.bypass.<ws>:<id>   a conversation's pane and its bypass switch — go
//     agents.<appearance keys>, agents.lang, agents.side, agents.botPanes, agents.botPaneW, agents.autoSpeak,
//     agents.voice.trim, agents.voice.vad, agents.wasm, cloudos.scheme.v1, cloudos.app.mode   preferences of the device — stay
//   localStorage, the Desktop: cloudos.windows.<class>, cloudos.widgets.<class>[.cleared], cloudos.news.read,
//     cloudos.agents.ui, cloudos.access.shown.<app> — go (the core keeps the windows and the widgets for the next session);
//     cloudos.appearance.v1, cloudos.files.view, cloudos.files.sort, cloudos.firstrun, cloudos.certwarn.until,
//     cloudos.screensaver.testMs — stay
//   sessionStorage: agents.calls, agents.calls.told (the marks of the bots' calls) — go; cloudos.login.sent (the guard
//     against bouncing to the login page) — stays
//   IndexedDB: agents-chat (the conversations' feeds) and agents-outbox (messages waiting for the network, read by the service worker too) —
//     emptied; agents-notes (when the worker closed a notification last, this browser's number) — stays
//   Cache Storage: the service workers' precaches and shell caches (agents-shell, agents-assets, cloudos-shell,
//     cloudos-wallpapers, cloudos-fonts) are the app, not the owner's data, and stay — the app must still open to show the
//     login page; no rule caches an API answer, and any cached request to an `/api/` path is deleted all the same
//   Push: this browser's push subscription is ended — a notification names projects and conversations
// A device that is disabled while it is offline keeps what it has until it next reaches the server and is refused: that is
// inherent to a cache on the device, and not solved here.

let leaving = false;
/** The clean-up has begun: nothing writes the owner's data again while the page leaves (state.svelte.ts, chatCache.ts,
 *  codeDrafts.svelte.ts, outbox.ts, botCalls.svelte.ts look here). */
export const forgetting = () => leaving;

const GOES = ['agents.ws', 'agents.fold', 'agents.foldd', 'agents.calls.seen', 'agents.read', 'agents.read.wait', 'cloudos.news.read', 'cloudos.agents.ui'];
const GOES_PREFIX = ['agents.draft.', 'agents.skills.', 'cloudos.agents.tab.', 'cloudos.agents.bypass.', 'cloudos.windows.', 'cloudos.widgets.', 'cloudos.access.shown.'];
const SESSION_GOES = ['agents.calls', 'agents.calls.told'];
/** The fields of `agents.ui` that are layout, not the owner's things. */
const UI_KEEPS = ['view', 'canvasBy', 'cols', 'settingsTab', 'routinesTab', 'chatEngine', 'sideTab'];
const DATABASES: [string, string][] = [['agents-chat', 'sessions'], ['agents-outbox', 'items']];

function storages() {
  try {
    for (const k of Object.keys(localStorage)) if (GOES.includes(k) || GOES_PREFIX.some((p) => k.startsWith(p))) localStorage.removeItem(k);
    const ui = localStorage.getItem('agents.ui');
    if (ui) {
      let kept: Record<string, unknown> = {};
      try { const u = JSON.parse(ui); if (u && typeof u === 'object') kept = Object.fromEntries(UI_KEEPS.filter((f) => f in u).map((f) => [f, u[f]])); } catch {}
      localStorage.setItem('agents.ui', JSON.stringify(kept));
    }
  } catch {}
  try { for (const k of SESSION_GOES) sessionStorage.removeItem(k); } catch {}
}

/** Empties `store` of the database `name` if there is one (a database that is not there is not made). */
function emptyDatabase(name: string, store: string): Promise<void> {
  return new Promise((resolve) => {
    try {
      if (typeof indexedDB === 'undefined') { resolve(); return; }
      const rq = indexedDB.open(name);
      rq.onupgradeneeded = () => { try { rq.transaction?.abort(); } catch {} };
      rq.onerror = () => resolve();
      rq.onblocked = () => resolve();
      rq.onsuccess = () => {
        const db = rq.result;
        if (!db.objectStoreNames.contains(store)) { db.close(); resolve(); return; }
        try { const t = db.transaction(store, 'readwrite'); t.objectStore(store).clear(); t.oncomplete = t.onerror = t.onabort = () => { db.close(); resolve(); }; }
        catch { db.close(); resolve(); }
      };
    } catch { resolve(); }
  });
}

async function cachedAnswers() {
  if (typeof caches === 'undefined') return;
  for (const name of await caches.keys()) {
    const c = await caches.open(name);
    for (const rq of await c.keys()) { try { if (new URL(rq.url).pathname.includes('/api/')) await c.delete(rq); } catch {} }
  }
}

async function push() {
  if (typeof navigator === 'undefined' || !navigator.serviceWorker) return;
  for (const reg of await navigator.serviceWorker.getRegistrations()) { const sub = await reg.pushManager?.getSubscription(); await sub?.unsubscribe(); }
}

/** The clean-up: what the owner's is goes, what is the app or a preference of the device stays (the list above). Done before
 *  the page leaves; it waits for no more than four seconds. */
export async function forgetOwnerData(): Promise<void> {
  leaving = true;
  storages();
  const work = Promise.allSettled([...DATABASES.map(([d, s]) => emptyDatabase(d, s)), cachedAnswers(), push()]);
  await Promise.race([work, new Promise((r) => setTimeout(r, 4000))]);
  // (what a writer had in flight when the clean-up began lands after it: once more)
  storages();
  await Promise.race([Promise.allSettled(DATABASES.map(([d, s]) => emptyDatabase(d, s))), new Promise((r) => setTimeout(r, 1000))]);
}
