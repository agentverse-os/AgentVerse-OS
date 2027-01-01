/* Addition to the generated "Agents" service worker: push notifications with actions, the icon badge,
   notification clicks and background sending of the outbox. Loaded from sw.js via importScripts. */
/* global self, clients */

const API = '/agents/api';
const ICON = '/agents/icon-192.png';

/* The worker's own words, in the language of the app: the page keeps it beside the notes (lib/lang.svelte.ts). What a push says the service has said in it already */
const WORDS = {
  en: { over: 'Settled on another device', late: 'Already settled', lateBody: 'This request waits for no answer any more: it was answered on another device, or the agent took it back', noAllow: 'Could not allow', noDeny: 'Could not deny', core: 'the core answered {n} — open the chat', offline: 'No connection to the server', unsent: 'the decision was not sent — open the chat', noStop: 'Could not interrupt the turn', unstopped: 'the turn goes on — open the chat', notReady: 'The server cannot do this yet. Reload the page' },
  ru: { over: 'Решено на другом устройстве', late: 'Уже решено', lateBody: 'Этот запрос больше не ждёт ответа: на него ответили на другом устройстве, или агент его снял', noAllow: 'Не удалось разрешить', noDeny: 'Не удалось отклонить', core: 'ответ ядра {n} — откройте беседу', offline: 'Нет связи с сервером', unsent: 'решение не отправлено — откройте беседу', noStop: 'Не удалось прервать ход', unstopped: 'ход не прерван — откройте беседу', notReady: 'Сервер этого ещё не умеет. Обновите страницу' },
  uk: { over: 'Вирішено на іншому пристрої', late: 'Уже вирішено', lateBody: 'Цей запит більше не чекає відповіді: на нього відповіли на іншому пристрої або агент його зняв', noAllow: 'Не вдалося дозволити', noDeny: 'Не вдалося відхилити', core: 'відповідь ядра {n} — відкрийте чат', offline: 'Немає зв’язку із сервером', unsent: 'рішення не надіслано — відкрийте чат', noStop: 'Не вдалося перервати хід', unstopped: 'хід не перервано — відкрийте чат', notReady: 'Сервер цього ще не вміє. Оновіть сторінку' },
  es: { over: 'Resuelto en otro dispositivo', late: 'Ya está resuelto', lateBody: 'Esta solicitud ya no espera respuesta: se contestó en otro dispositivo o el agente la retiró', noAllow: 'No se pudo permitir', noDeny: 'No se pudo denegar', core: 'el núcleo respondió {n}: abre el chat', offline: 'Sin conexión con el servidor', unsent: 'la decisión no se envió: abre el chat', noStop: 'No se pudo interrumpir el turno', unstopped: 'el turno sigue: abre el chat', notReady: 'El servidor aún no sabe hacer esto. Recarga la página' },
};
async function wordsNow() { const l = await noteOf('lang', ''); return WORDS[l] || WORDS[(navigator.language || 'en').slice(0, 2)] || WORDS.en; }

async function windowsOf() {
  try { return await clients.matchAll({ type: 'window', includeUncontrolled: true }); } catch { return []; }
}
function tell(list, msg) { for (const w of list) { try { w.postMessage(msg); } catch {} } }
async function setBadge(n) {
  try { if (!('setAppBadge' in navigator)) return; if (n > 0) await navigator.setAppBadge(n); else await navigator.clearAppBadge(); } catch {}
}

async function notify(title, opts) {
  try { await self.registration.showNotification(title, opts); return true; } catch (e) { return false; }   // no permission — the windows still get to know
}

/* A window of "Agents" (at /agents/ — a tab of its own or a window of the Desktop): the one that tells the owner a push it gets; the Desktop at "/" of the
   same origin has no listener of the pushes */
function isAgents(w) { try { return /^\/agents(\/|$)/.test(new URL(w.url).pathname); } catch { return false; } }

/* Push payload → always to the windows, a notification — only if no window is visible (or force, e.g. a test); the bot's call (`bot_notify`) — only if
   no window of "Agents" is visible: a visible Desktop does not tell it, and a hidden tab of "Agents" leaves a call that went by push to the device
   (botCalls.svelte.ts). So is what a room of the bots has to say: App.svelte tells it */
const OF_AGENTS = ['bot_notify', 'room', 'room_ask'];
async function handlePush(d) {
  const wins = await windowsOf();
  if (typeof d.badge === 'number') await setBadge(d.badge);
  const visible = wins.some((w) => w.visibilityState === 'visible' && (!OF_AGENTS.includes(d.kind) || isAgents(w)));
  if (d.kind === 'over') return inTurn(async () => { await closeOver(d.over); return over(d, visible); });
  await closeOver(d.over);
  tell(wins, { kind: 'push', data: d });
  if (visible && !d.force) { if (ASKS.includes(d.kind)) void gone(d); return { shown: false, reason: 'visible' }; }
  const actions = Array.isArray(d.actions) ? d.actions.slice(0, 2) : [];
  const shown = await notify(d.title || 'AgentVerse Agents', {
    body: d.body || '', icon: ICON, badge: ICON, tag: d.tag || undefined, renotify: !!d.renotify && !!d.tag, data: d, actions,
    // (a step of a workflow waits for the owner, and so does a room that stands: it stays as a request for a permission does)
    requireInteraction: ['permission', 'flow_ask', 'room_ask'].includes(d.kind), silent: false,
  });
  return { shown };
}

/* What is over goes from the device (agents/src/notesover.rs): a request answered on another one, an answer read there. Every push says which of ours are (`over`:
   [tag, number] — a later one under the same tag has a greater number and stays); one made for that alone comes only for a request (`kind: 'over'`). It has
   nothing to show, and that a browser forgives a few times: Chrome then shows a line of its own. So: while another notification of ours stands, or a window of the
   app is seen, the one that is over is just closed; with none it is closed too, at most four times a day by the worker's own count — over that, or for a month
   once Chrome's line was met, a quiet one stands in its place, with no buttons. A page that is open does the same (lib/notesOver.ts) */
const ASKS = ['permission', 'ask', 'flow_ask', 'room_ask'];
const CHROMES = 'user_visible_auto_notification';
const DAY = 86400000;
const SILENT_MAX = 4;
async function standing() { try { return await self.registration.getNotifications(); } catch { return []; } }
async function closeOver(list) {
  if (!Array.isArray(list) || !list.length) return;
  for (const n of await standing()) {
    const o = list.find((x) => Array.isArray(x) && x[0] === n.tag); const note = n.data && typeof n.data.note === 'number' ? n.data.note : null;
    if (o && !(note !== null && typeof o[1] === 'number' && note > o[1])) n.close();
  }
}
/* One behind another: a phone that was off is brought several of them at once, and each has to know what the one before it has closed and counted */
let turns = Promise.resolve();
function inTurn(what) { const now = turns.then(what); turns = now.catch(() => {}); return now; }
async function over(d, visible) {
  let met = false; const all = await standing();
  for (const n of all) if (n.tag === CHROMES) { n.close(); met = true; }
  const now = Date.now(); if (met) await keepNote('met', now);
  if (visible) return { shown: false, reason: 'visible' };
  if (all.some((n) => n.tag !== CHROMES && n.tag !== d.tag)) return { shown: false, reason: 'others' };
  /* (a later request under the same tag stands there: it is not to be written over) */
  if (all.some((n) => n.tag === d.tag)) return { shown: false, reason: 'newer' };
  /* (a clock that was set back takes nothing off the count) */
  const near = (t, ms) => typeof t === 'number' && Math.abs(now - t) < ms; const kept = await noteOf('silent', null); const silent = Array.isArray(kept) ? kept.filter((t) => near(t, DAY)) : [];
  if (!met && !near(await noteOf('met', 0), 30 * DAY) && silent.length < SILENT_MAX && (await keepNote('silent', [...silent, now]))) return { shown: false, reason: 'closed' };
  const shown = await notify(d.title || (await wordsNow()).over, { body: d.body || '', icon: ICON, badge: ICON, tag: d.tag || undefined, renotify: false, silent: true, requireInteraction: false, data: { kind: 'over', tag: d.tag, note: d.note, url: d.url } });
  return { shown, quiet: true };
}
/* One that stands here no more, by the owner's hand or by ours: nothing has to be sent to close it */
async function gone(d) { if (typeof d.note === 'number' && d.tag) await askNotes({ gone: [[d.tag, d.note]] }); }
async function askNotes(body) {
  try {
    const sub = await self.registration.pushManager.getSubscription();
    const r = await fetch(`${API}/push/notes`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ ...(sub ? { endpoint: sub.endpoint } : {}), ...body }) });
    const j = r.ok ? await r.json() : null; return j && Array.isArray(j.over) ? j.over : null;
  } catch { return null; }
}
/* What the worker remembers by itself: when it closed one and showed nothing (`silent`), when it met Chrome's line (`met`), the number of this browser among the owner's devices (`device`: lib/device.ts) */
function notesDb() {
  return new Promise((resolve, reject) => {
    const rq = indexedDB.open('agents-notes', 1); rq.onupgradeneeded = () => { if (!rq.result.objectStoreNames.contains('kv')) rq.result.createObjectStore('kv'); };
    rq.onsuccess = () => resolve(rq.result); rq.onerror = rq.onblocked = () => reject(rq.error);
  });
}
async function noteOf(key, none) { try { const db = await notesDb(); return await new Promise((resolve) => { const rq = db.transaction('kv', 'readonly').objectStore('kv').get(key); rq.onsuccess = () => { db.close(); resolve(rq.result === undefined ? none : rq.result); }; rq.onerror = () => { db.close(); resolve(none); }; }); } catch { return none; } }
/* (false — it was not kept: then nothing is counted, and nothing goes unseen) */
async function keepNote(key, v) { try { const db = await notesDb(); return await new Promise((resolve) => { const tx = db.transaction('kv', 'readwrite'); tx.objectStore('kv').put(v, key); tx.oncomplete = () => { db.close(); resolve(true); }; tx.onerror = tx.onabort = () => { db.close(); resolve(false); }; }); } catch { return false; } }

self.addEventListener('push', (event) => {
  let d = {};
  try { d = event.data ? event.data.json() : {}; } catch { d = { title: 'AgentVerse Agents', body: event.data ? event.data.text() : '' }; }
  event.waitUntil(handlePush(d));
});

/* Why an answer was refused, in the words of its body, without the core's mark of whose they are ("agentd: 400 — …"); '' — it has none. An old notification
   under a question still has "Allow": the number of the status alone looks like a broken server. Only words written for the owner: not a
   code of the sign-in (`login_required`), and without the id of the request, wherever in the sentence it stands */
async function refusal(r) {
  try { const w = String((await r.json()).error ?? ''); return /\s/.test(w.trim()) ? w.replace(/^agentd: \d{3} — /, '').replace(/ [0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}(?![0-9a-f])/g, '').slice(0, 300) : ''; } catch { return ''; }
}

/* Notification action: "Allow/Deny" — an answer to the core from the worker, a tap on the body — focus or a new window on the conversation.
   Extracted into a function: the same code is run by the {kind:'notification-action'} message (checks without a real click). */
async function onNotificationAction(action, d) {
    if ((action === 'allow' || action === 'deny') && d.project && d.id && d.request_id) {
      try {
        const by = await noteOf('device', '');
        const r = await fetch(`${API}/core/projects/${encodeURIComponent(d.project)}/sessions/${encodeURIComponent(d.id)}/permission`, {
          method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ request_id: d.request_id, behavior: action, ...(by ? { by } : {}) }),
        });
        /* (the request is over — answered on another device, or the agent waits for it no more —, and that is no failure) */
        const late = !r.ok && ((await askNotes({ shown: [{ ...d, kind: 'permission', tag: d.tag || `perm-${d.id}`, pressed: true }] })) || []).length > 0;
        if (late) await notify((await wordsNow()).late, { body: (await wordsNow()).lateBody, icon: ICON, tag: `perm-fail-${d.id}`, data: { url: d.url } });
        else if (!r.ok) { const w = await wordsNow(); await notify(action === 'allow' ? w.noAllow : w.noDeny, { body: (await refusal(r)) || w.core.replace('{n}', r.status), icon: ICON, tag: `perm-fail-${d.id}`, data: { url: d.url } }); }
        tell(await windowsOf(), { kind: 'permission-answered', data: d, behavior: action, ok: r.ok, status: r.status });
      } catch (e) {
        await notify((await wordsNow()).offline, { body: (await wordsNow()).unsent, icon: ICON, tag: `perm-fail-${d.id}`, data: { url: d.url } });
        tell(await windowsOf(), { kind: 'permission-answered', data: d, behavior: action, ok: false, error: String(e) });
      }
      return;
    }
    // a command running for hours: "Interrupt turn" right from the notification
    if (action === 'interrupt' && d.project && d.id) {
      try {
        const r = await fetch(`${API}/core/projects/${encodeURIComponent(d.project)}/sessions/${encodeURIComponent(d.id)}/interrupt`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' });
        if (!r.ok) await notify((await wordsNow()).noStop, { body: (await wordsNow()).core.replace('{n}', r.status), icon: ICON, tag: `long-fail-${d.id}`, data: { url: d.url } });
        tell(await windowsOf(), { kind: 'turn-interrupted', data: d, ok: r.ok, status: r.status });
      } catch (e) {
        await notify((await wordsNow()).offline, { body: (await wordsNow()).unstopped, icon: ICON, tag: `long-fail-${d.id}`, data: { url: d.url } });
        tell(await windowsOf(), { kind: 'turn-interrupted', data: d, ok: false, error: String(e) });
      }
      return;
    }
    const url = d.url || '/agents/';
    const wins = await windowsOf();
    const mine = wins.find((w) => { try { return new URL(w.url).pathname.startsWith('/agents'); } catch { return false; } });
    if (mine) {
      try { await mine.focus(); } catch {}
      tell([mine], { kind: 'open', data: d, url });
    } else {
      try { await clients.openWindow(url); } catch {}
    }
}

self.addEventListener('notificationclick', (event) => {
  const d = (event.notification && event.notification.data) || {};
  event.notification.close();
  event.waitUntil(Promise.all([onNotificationAction(event.action, d), ASKS.includes(d.kind) ? gone(d) : null]));
});

/* (put away by the owner, the request waits on: it is not here any more) */
self.addEventListener('notificationclose', (event) => { const d = (event.notification && event.notification.data) || {}; if (ASKS.includes(d.kind)) event.waitUntil(gone(d)); });

/* The push service reissued the subscription: subscribe anew with the server key, tell it the new endpoint, remove the old one —
   otherwise the server gets a 410, removes the device, and the phone quietly stops receiving notifications */
function b64ToBytes(b64) { const pad = '='.repeat((4 - (b64.length % 4)) % 4); const raw = atob((b64 + pad).replace(/-/g, '+').replace(/_/g, '/')); return Uint8Array.from(raw, (c) => c.charCodeAt(0)); }
self.addEventListener('pushsubscriptionchange', (event) => {
  event.waitUntil((async () => {
    try {
      const info = await (await fetch(`${API}/push`)).json();
      const sub = await self.registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: b64ToBytes(info.public_key) });
      const j = sub.toJSON();
      await fetch(`${API}/push/subscribe`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ endpoint: sub.endpoint, keys: j.keys, ua: navigator.userAgent || '' }) });
      await askNotes({ closes: true });
      const old = event.oldSubscription && event.oldSubscription.endpoint;
      if (old && old !== sub.endpoint) await fetch(`${API}/push/subscribe`, { method: 'DELETE', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ endpoint: old }) });
    } catch (e) {}
  })());
});

/* ---- outbox without a network: IndexedDB agents-outbox, store items {id, project, session, content, text, at, error} ---- */
function outboxDb() {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open('agents-outbox', 1);
    req.onupgradeneeded = () => { const db = req.result; if (!db.objectStoreNames.contains('items')) db.createObjectStore('items', { keyPath: 'id' }); };
    req.onsuccess = () => resolve(req.result); req.onerror = () => reject(req.error);
  });
}
function allItems(db) {
  return new Promise((resolve, reject) => { const tx = db.transaction('items', 'readonly'); const rq = tx.objectStore('items').getAll(); rq.onsuccess = () => resolve(rq.result || []); rq.onerror = () => reject(rq.error); });
}
function putItem(db, item) { return new Promise((resolve, reject) => { const tx = db.transaction('items', 'readwrite'); tx.objectStore('items').put(item); tx.oncomplete = () => resolve(); tx.onerror = () => reject(tx.error); }); }
function delItem(db, id) { return new Promise((resolve, reject) => { const tx = db.transaction('items', 'readwrite'); tx.objectStore('items').delete(id); tx.oncomplete = () => resolve(); tx.onerror = () => reject(tx.error); }); }
/* Claim a record before sending in one transaction: the worker and the app itself may send at the same time, there must be no double send */
function claimItem(db, id) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction('items', 'readwrite'); const st = tx.objectStore('items'); const rq = st.get(id); let ok = false;
    rq.onsuccess = () => { const it = rq.result; if (!it || it.error || (it.sending && Date.now() - it.sending < 60000)) return; ok = true; st.put({ ...it, sending: Date.now() }); };
    tx.oncomplete = () => resolve(ok); tx.onerror = () => reject(tx.error);
  });
}

/* How long a message has waited here (lib/outbox.ts `waitedSince`): what was said in its chat meanwhile the owner has not seen */
const waitedSince = (it) => { const ms = Date.now() - (it.at || 0); return ms > 3000 ? ms : 0; };

/* Send the queue in order: success — the record goes; 4xx — stays with the error text (there is a network, but the message was not accepted); a network error —
   stop, retry next time. A record is changed only while it is there: a message the owner has taken away meanwhile does not come back */
async function flushOutbox() {
  let db; try { db = await outboxDb(); } catch { return; }
  const items = (await allItems(db)).sort((a, b) => (a.at || 0) - (b.at || 0));
  let sent = 0;
  for (const it of items) {
    if (it.error || it.room) continue;   // (the rooms' go below)
    if (!(await claimItem(db, it.id))) continue;
    let r;
    try {
      /* a message to a bot's conversation goes through the host's inbox under its own request_id: sent again after a broken connection,
         it is the same record */
      r = it.inbox && typeof it.inbox.bot === 'string'
        ? await fetch(`${API}/bots/${encodeURIComponent(it.inbox.bot)}/inbox`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ chat: it.inbox.chat, content: it.content, request_id: it.inbox.request_id, ...(waitedSince(it) ? { waited: waitedSince(it) } : {}) }) })
        : await fetch(`${API}/core/projects/${encodeURIComponent(it.project)}/sessions/${encodeURIComponent(it.session)}/prompt`, {
        method: 'POST', headers: { 'Content-Type': 'application/json', ...(waitedSince(it) ? { 'X-Agents-Waited': String(waitedSince(it)) } : {}) }, body: JSON.stringify({ content: it.content }),
      });
    } catch { await changeItem(db, it.id, { sending: 0 }); break; }
    if (r.ok) { await delItem(db, it.id); sent++; continue; }
    // (the word of a refusal by a spending limit — 402 with `code: "spending_stop"`, `reason` — is kept beside its text: the app says it
    // as a send does; lib/outbox.ts `refusalWord`)
    if (r.status >= 400 && r.status < 500) {
      let msg = `HTTP ${r.status}`; const more = {};
      try { const j = await r.json(); msg = j.error || msg; const word = (v) => (typeof v === 'string' && /^[a-z_]{1,40}$/.test(v) ? v : undefined); if (r.status === 402 && word(j.code)) { more.code = j.code; if (word(j.reason)) more.reason = j.reason; } } catch {}
      await changeItem(db, it.id, { sending: 0, error: msg, ...more }); continue;
    }
    await changeItem(db, it.id, { sending: 0 }); break;
  }
  const rooms = await flushRooms(db);
  /* (what has no files to wait for goes first; then the files, and behind the last piece of a message that message) */
  const files = await flushFiles(db, async () => { const more = await flushRooms(db); rooms.sent += more.sent; rooms.waits = more.waits; });
  tell(await windowsOf(), { kind: 'outbox', sent: sent + rooms.sent });
  return rooms.waits || files;
}

/* The messages of the rooms: lib/outbox.ts `flushRooms` in the worker's words — one at a time in the order they were written, a refusal is an answer with a code
   (`why`), anything else is no word on the message. One sender of all: the lock is held by whoever sends and goes with it, so what a closed window was sending is
   taken up here. `sent` — those that had waited: one that goes at its press is no news. `waits` — something had no answer. */
function changeItem(db, id, patch) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction('items', 'readwrite'); const st = tx.objectStore('items'); const rq = st.get(id); let there = false;
    rq.onsuccess = () => { if (rq.result) { there = true; st.put({ ...rq.result, ...(typeof patch === 'function' ? patch(rq.result) : patch) }); } };   /* (taken away by the owner meanwhile: it stays away, and `false` says so) */
    tx.oncomplete = () => resolve(there); tx.onerror = tx.onabort = () => reject(tx.error);
  });
}
/* A message with files that go before it: those of them that are not whole on the host */
const filesOf = (it) => ((it.room && it.room.files) || []).filter((f) => f.file !== undefined);
const dueOf = (it) => filesOf(it).filter((f) => f.have < f.size);
const have = (db, it, file, n) => changeItem(db, it.id, (x) => ({ room: { ...x.room, files: x.room.files.map((f) => (f.file === file ? { ...f, have: n } : f)) } }));
async function flushRooms(db) {
  const out = { sent: 0, waits: false };
  const pass = async () => {
    /* (one whose files are on their way holds its own room alone — `busy` —, and no word of the network) */
    const held = new Set(); const busy = new Set(); const tried = new Set();
    for (;;) {
      const it = (await allItems(db)).filter((x) => x.room && !x.why && !tried.has(x.id) && !held.has(x.room.id) && !busy.has(x.room.id)).sort((a, b) => (a.at || 0) - (b.at || 0))[0];
      if (!it) break;
      tried.add(it.id); if (dueOf(it).length) { busy.add(it.room.id); continue; }
      const { id, rid, to, all, shown } = it.room; const own = filesOf(it); const files = own.length ? own.map((f) => ({ file: f.file, name: f.name })) : it.room.files || []; const long = 30000 + files.reduce((n, f) => n + (f.data ? f.data.length : 0), it.text.length) / 20;
      let r = null; let said = null;
      try {
        r = await fetch(`${API}/rooms/${encodeURIComponent(id)}/messages`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ rid, text: it.text, files, to, all, shown, ...(waitedSince(it) ? { waited: waitedSince(it) } : {}) }), signal: AbortSignal.timeout ? AbortSignal.timeout(long) : undefined });
        said = await r.json();
      } catch { said = null; }
      if (r && r.ok && said && said.line) { await delItem(db, it.id); await letFiles(own); if (it.sending === 0) out.sent++; continue; }
      let why = r && !r.ok && said && typeof said.why === 'string' && /^[a-z_]{1,20}$/.test(said.why) ? said.why : '';
      /* (a file is not whole there after all: no refusal, the rest of it goes — here, or with the app) */
      if (why === 'upload') { const f = own.find((x) => x.file === said.file); if (f) await have(db, it, f.file, Math.max(0, Math.min(Number(said.have) || 0, f.size - 1))); why = ''; if (f) { busy.add(id); out.waits = true; continue; } }
      await changeItem(db, it.id, why ? { sending: 0, why, error: typeof said.error === 'string' ? said.error : `HTTP ${r.status}` } : { sending: 0 });
      if (why) continue;
      out.waits = true; if (!r) break;
      held.add(id);
    }
    /* (what stands behind one that had no answer waits too, and says so) */
    if (out.waits) for (const x of await allItems(db)) if (x.room && !x.why && x.sending !== 0 && !busy.has(x.room.id)) await changeItem(db, x.id, { sending: 0 });
  };
  try { if (navigator.locks) await navigator.locks.request('agents-outbox-rooms', pass); else await pass(); } catch { out.waits = true; }
  return out;
}

/* The files of the messages: lib/outbox.ts `pieces` in the worker's words. Their bytes stand in Cache Storage under the address they go to (lib/uploads.ts); they
   go in pieces, one sender of all the windows and the worker, by the lock `agents-files`. Behind every piece it is looked anew what is to go: a message taken away
   goes no further, and of several rooms the one with the least left is first. `whole` — the last piece of a message has gone. True — something waits for the
   network, or for a window. */
const FILES = 'agents-files';
const PIECE = 512 * 1024;
async function bytesOf(file) { try { const r = await (await caches.open(FILES)).match(`${API}/uploads/${file}`); return r ? await r.blob() : null; } catch { return null; } }
async function letFiles(files) { if (!files.length) return; try { const c = await caches.open(FILES); for (const f of files) await c.delete(`${API}/uploads/${f.file}`); } catch {} }
async function ask(method, url, body, ms) {
  let r = null; let said = null;
  try { r = await fetch(url, { method, ...(body ? { body, headers: { 'Content-Type': 'application/octet-stream' } } : {}), cache: 'no-store', signal: AbortSignal.timeout ? AbortSignal.timeout(ms) : undefined }); said = await r.json(); } catch { said = null; }
  const why = r && !r.ok && said && typeof said.why === 'string' && /^[a-z_]{1,20}$/.test(said.why) ? said.why : ''; return { ok: !!(r && r.ok && said && typeof said.have === 'number'), said, why, status: r ? r.status : 0 };
}
async function flushFiles(db, whole) {
  const gone = new Set(); const due = async () => (await allItems(db)).filter((x) => x.room && !x.why && !gone.has(x.id) && dueOf(x).length).sort((a, b) => (a.at || 0) - (b.at || 0)); if (!(await due()).length) return false;
  let waits = false; const line = typeof BroadcastChannel === 'undefined' ? null : new BroadcastChannel(FILES); const says = (m) => { if (line) line.postMessage(m); }; const left = (x) => dueOf(x).reduce((n, f) => n + f.size - f.have, 0);
  const pass = async () => {
    const bytes = new Map(); const asked = new Set(); let still = 0;
    for (;;) {
      const all = await due(); if (!all.length) return; const it = all.filter((x, i) => all.findIndex((y) => y.room.id === x.room.id) === i).reduce((a, b) => (left(b) < left(a) ? b : a)); const f = dueOf(it)[0];
      /* (none here: the browser did not keep them — a window has them, or nobody: that a window finds out, and says it) */
      const b = bytes.get(f.file) || (await bytesOf(f.file)); if (!b) { gone.add(it.id); waits = true; continue; } bytes.set(f.file, b); const at = `${API}/uploads/${encodeURIComponent(f.file)}`;
      const a = f.have && !asked.has(f.file) ? await ask('GET', at, null, 30000) : await ask('PUT', `${at}?at=${f.have}&size=${f.size}`, b.slice(f.have, f.have + PIECE), 30000 + PIECE / 20);
      /* (a 404 with no code is a service from before the files, put back: waiting brings it no such address) */
      if (!a.ok && !a.why && a.status === 404) { a.why = 'not_ready'; a.said = { error: (await wordsNow()).notReady }; }
      if (!a.ok && a.why) { const no = a.said; await changeItem(db, it.id, { sending: 0, why: a.why, error: typeof no.error === 'string' ? no.error : `HTTP ${a.status}`, ...(no.of ? { no: { of: no.of, used: no.used, max: no.max, old: no.old, rooms: no.rooms } } : {}) }); says({}); continue; }
      const n = !a.ok ? f.have : a.said.whole ? f.size : Math.max(0, Math.min(a.said.have, f.size - 1)); still = a.ok && (n !== f.have || !asked.has(f.file)) ? 0 : still + 1; asked.add(f.file);
      if (!a.ok || still > 3) { waits = true; for (const x of await due()) if (x.sending !== 0) await changeItem(db, x.id, { sending: 0 }); says({}); return; }
      if (!(await have(db, it, f.file, n))) { try { await fetch(at, { method: 'DELETE' }); } catch {} continue; } says({ file: f.file, have: n });
      if (it.sending === 0) { for (const x of await due()) if (x.sending === 0) await changeItem(db, x.id, { sending: Date.now() }); says({}); }
      if (a.said.whole) { bytes.delete(f.file); if (dueOf(it).length === 1) { await whole(); says({}); } }
    }
  };
  try { if (navigator.locks) await navigator.locks.request(FILES, pass); else await pass(); } catch { waits = true; }
  /* (a window had the lock, and was shut behind its last piece) */
  if (!waits) await whole(); if (line) line.close(); return waits;
}

/* (a message of a room that had no answer: the browser is told that the sync is not done, and comes with it again) */
self.addEventListener('sync', (event) => { if (event.tag === 'agents-outbox') event.waitUntil(flushOutbox().then((waits) => { if (waits) throw new Error('a message waits for the service'); })); });
self.addEventListener('message', (event) => {
  const m = event.data || {};
  if (m.kind === 'flush-outbox') event.waitUntil(flushOutbox());
  /* (lib/notesOver.ts asks whether this worker knows how to close, and says the number of this browser) */
  else if (m.kind === 'can') event.waitUntil((async () => { if (typeof m.device === 'string') await keepNote('device', m.device); tell([event.source].filter(Boolean), { kind: 'can', closes: true }); })());
  else if (m.kind === 'notification-action') event.waitUntil(onNotificationAction(m.action, m.data || {}));
  else if (m.kind === 'simulate-push') event.waitUntil(handlePush(m.data || {}).then((r) => tell([event.source].filter(Boolean), { kind: 'push-handled', ...r })));   // checks: the same path as a real push
});
