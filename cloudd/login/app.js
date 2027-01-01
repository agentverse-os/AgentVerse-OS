// The panel login page: served by the core at /login without a session (cloudd/src/login_api.rs), with a strict
// Content-Security-Policy — no framework, no inline code, no request to any other origin. It asks the core what to offer
// (`GET /api/auth/state`) and runs one of three ceremonies: a login with a passkey, a new device by a one-time code with a
// passkey of its own, a device by the code alone. Every text from outside — the server's refusals, the address — goes into
// the page as text, never as HTML.
(() => {
  'use strict';

  // ---- words: en (what a missing one falls back to), ru, uk, es; `_phone` / `_tablet` / `_computer` — the variant for the kind of device ----
  const WORDS = {
    ru: {
      title: 'Вход — AgentVerse OS', wait: 'Проверяем вход…', server: 'сервер {name}', back: 'Назад',
      loginTitle: 'Вход',
      loginText_phone: 'Подтвердите, что это вы. Телефон спросит отпечаток, лицо или код экрана.',
      loginText_tablet: 'Подтвердите, что это вы. Планшет спросит отпечаток, лицо или код экрана.',
      loginText_computer: 'Подтвердите, что это вы. Компьютер спросит отпечаток, лицо или PIN-код.',
      loginGo: 'Войти', toCode: 'Войти кодом без ключа', toPair: 'Это новое устройство',
      remember_phone: 'Вход запоминается на этом телефоне', remember_tablet: 'Вход запоминается на этом планшете', remember_computer: 'Вход запоминается на этом компьютере',
      pairTitle: 'Новое устройство', codeLabel: 'Код с сервера или с другого устройства', nameLabel: 'Как назвать это устройство',
      codeHint: 'Код показывает устройство, с которого вы уже вошли, или команда на сервере.', pairGo: 'Создать ключ входа',
      codeTitle: 'Вход кодом', codeText: 'На этом устройстве нет ключа входа. Код покажет другое ваше устройство или сервер.', codeGo: 'Войти',
      codeTitleKey: 'Вход кодом без ключа', codeTextKey: 'Для входа без ключа нужен код, выданный на сервере для устройства без ключа:',
      toPasskey: 'Войти ключом входа', codeSmall: 'Вход запоминается так же. Менять вход и устройства можно с устройства с ключом входа.',
      offTitle: 'Вход выключен', offText: 'Панель сейчас открывается без входа — входить не нужно.', offGo: 'Открыть панель', offCode: 'У меня есть код для этого устройства',
      goingTitle: 'Вход выполнен', goingText: 'Открываем панель…',
      failTitle: 'Нет связи с панелью', failText: 'Страница входа не получила ответа. Проверьте сеть и повторите.', retry: 'Повторить',
      cancelled: 'Запрос отменён или время вышло. Можно попробовать ещё раз.', generic: 'Не получилось. Попробуйте ещё раз.',
      offline: 'Нет связи с панелью. Проверьте сеть и повторите.', codeShort: 'Введите все 8 цифр кода.',
      known: 'Ключ входа на этом устройстве уже есть — войдите им.',
      whyBrowser: 'Этот браузер не умеет ключи входа — войдите кодом.',
      whyInsecure: 'Ключи входа работают только по защищённому адресу (https) — войдите кодом.',
      whyIp: 'Ключи входа недоступны: панель открыта по IP-адресу, а ключу нужно имя сервера. Войдите кодом.',
      whyHost: 'Ключи входа работают только по основному адресу панели. Откройте панель по нему или войдите кодом.',
      dev_phone: 'Телефон', dev_tablet: 'Планшет', dev_computer: 'Компьютер',
    },
    en: {
      title: 'Sign in — AgentVerse OS', wait: 'Checking the sign-in…', server: 'server {name}', back: 'Back',
      loginTitle: 'Sign in',
      loginText_phone: 'Confirm it is you. Your phone will ask for a fingerprint, your face or the screen lock.',
      loginText_tablet: 'Confirm it is you. Your tablet will ask for a fingerprint, your face or the screen lock.',
      loginText_computer: 'Confirm it is you. Your computer will ask for a fingerprint, your face or its PIN.',
      loginGo: 'Sign in', toCode: 'Sign in with a code, without a passkey', toPair: 'This is a new device',
      remember_phone: 'The sign-in is remembered on this phone', remember_tablet: 'The sign-in is remembered on this tablet', remember_computer: 'The sign-in is remembered on this computer',
      pairTitle: 'New device', codeLabel: 'Code from the server or from another device', nameLabel: 'Name this device',
      codeHint: 'The code is shown by a device you are already signed in on, or by a command on the server.', pairGo: 'Create a passkey',
      codeTitle: 'Sign in with a code', codeText: 'This device has no passkey. Another of your devices or the server will show you a code.', codeGo: 'Sign in',
      codeTitleKey: 'Sign in without a passkey', codeTextKey: 'Signing in without a passkey needs a code issued on the server for a device without one:',
      toPasskey: 'Sign in with a passkey', codeSmall: 'The sign-in is remembered the same way. The sign-in and the devices are changed from a device with a passkey.',
      offTitle: 'Sign-in is off', offText: 'The panel opens without signing in right now — there is nothing to sign in to.', offGo: 'Open the panel', offCode: 'I have a code for this device',
      goingTitle: 'Signed in', goingText: 'Opening the panel…',
      failTitle: 'No connection to the panel', failText: 'The sign-in page got no answer. Check the network and try again.', retry: 'Try again',
      cancelled: 'The request was cancelled or timed out. You can try again.', generic: 'That did not work. Please try again.',
      offline: 'No connection to the panel. Check the network and try again.', codeShort: 'Enter all 8 digits of the code.',
      known: 'This device already has a passkey — sign in with it.',
      whyBrowser: 'This browser cannot use passkeys — sign in with a code.',
      whyInsecure: 'Passkeys work only over a secure address (https) — sign in with a code.',
      whyIp: 'Passkeys are not available: the panel is opened by an IP address, and a passkey needs the server’s name. Sign in with a code.',
      whyHost: 'Passkeys work only at the panel’s main address. Open the panel there, or sign in with a code.',
      dev_phone: 'Phone', dev_tablet: 'Tablet', dev_computer: 'Computer',
    },
    uk: {
      title: 'Вхід — AgentVerse OS', wait: 'Перевіряємо вхід…', server: 'сервер {name}', back: 'Назад',
      loginTitle: 'Вхід',
      loginText_phone: 'Підтвердьте, що це ви. Телефон запитає відбиток, обличчя або код екрана.',
      loginText_tablet: 'Підтвердьте, що це ви. Планшет запитає відбиток, обличчя або код екрана.',
      loginText_computer: 'Підтвердьте, що це ви. Комп’ютер запитає відбиток, обличчя або PIN-код.',
      loginGo: 'Увійти', toCode: 'Увійти кодом без ключа', toPair: 'Це новий пристрій',
      remember_phone: 'Вхід запам’ятовується на цьому телефоні', remember_tablet: 'Вхід запам’ятовується на цьому планшеті', remember_computer: 'Вхід запам’ятовується на цьому комп’ютері',
      pairTitle: 'Новий пристрій', codeLabel: 'Код із сервера або з іншого пристрою', nameLabel: 'Як назвати цей пристрій',
      codeHint: 'Код показує пристрій, з якого ви вже увійшли, або команда на сервері.', pairGo: 'Створити ключ входу',
      codeTitle: 'Вхід кодом', codeText: 'На цьому пристрої немає ключа входу. Код покаже інший ваш пристрій або сервер.', codeGo: 'Увійти',
      codeTitleKey: 'Вхід кодом без ключа', codeTextKey: 'Для входу без ключа потрібен код, виданий на сервері для пристрою без ключа:',
      toPasskey: 'Увійти ключем входу', codeSmall: 'Вхід запам’ятовується так само. Змінювати вхід і пристрої можна з пристрою з ключем входу.',
      offTitle: 'Вхід вимкнено', offText: 'Панель зараз відкривається без входу — входити не потрібно.', offGo: 'Відкрити панель', offCode: 'У мене є код для цього пристрою',
      goingTitle: 'Вхід виконано', goingText: 'Відкриваємо панель…',
      failTitle: 'Немає зв’язку з панеллю', failText: 'Сторінка входу не отримала відповіді. Перевірте мережу й повторіть.', retry: 'Повторити',
      cancelled: 'Запит скасовано або час вийшов. Можна спробувати ще раз.', generic: 'Не вдалося. Спробуйте ще раз.',
      offline: 'Немає зв’язку з панеллю. Перевірте мережу й повторіть.', codeShort: 'Введіть усі 8 цифр коду.',
      known: 'Ключ входу на цьому пристрої вже є — увійдіть ним.',
      whyBrowser: 'Цей браузер не вміє ключі входу — увійдіть кодом.',
      whyInsecure: 'Ключі входу працюють лише за захищеною адресою (https) — увійдіть кодом.',
      whyIp: 'Ключі входу недоступні: панель відкрито за IP-адресою, а ключу потрібне ім’я сервера. Увійдіть кодом.',
      whyHost: 'Ключі входу працюють лише за основною адресою панелі. Відкрийте панель за нею або увійдіть кодом.',
      dev_phone: 'Телефон', dev_tablet: 'Планшет', dev_computer: 'Комп’ютер',
    },
    es: {
      title: 'Acceso — AgentVerse OS', wait: 'Comprobando el acceso…', server: 'servidor {name}', back: 'Atrás',
      loginTitle: 'Acceso',
      loginText_phone: 'Confirma que eres tú. El teléfono pedirá la huella, la cara o el bloqueo de pantalla.',
      loginText_tablet: 'Confirma que eres tú. La tableta pedirá la huella, la cara o el bloqueo de pantalla.',
      loginText_computer: 'Confirma que eres tú. El ordenador pedirá la huella, la cara o el PIN.',
      loginGo: 'Entrar', toCode: 'Entrar con un código, sin llave', toPair: 'Es un dispositivo nuevo',
      remember_phone: 'El acceso se recuerda en este teléfono', remember_tablet: 'El acceso se recuerda en esta tableta', remember_computer: 'El acceso se recuerda en este ordenador',
      pairTitle: 'Dispositivo nuevo', codeLabel: 'Código del servidor o de otro dispositivo', nameLabel: 'Cómo llamar a este dispositivo',
      codeHint: 'El código lo muestra un dispositivo en el que ya has entrado, o un comando en el servidor.', pairGo: 'Crear una llave de acceso',
      codeTitle: 'Entrar con un código', codeText: 'Este dispositivo no tiene llave de acceso. Otro de tus dispositivos o el servidor te mostrará un código.', codeGo: 'Entrar',
      codeTitleKey: 'Entrar sin llave de acceso', codeTextKey: 'Para entrar sin llave hace falta un código emitido en el servidor para un dispositivo sin llave:',
      toPasskey: 'Entrar con la llave de acceso', codeSmall: 'El acceso se recuerda igual. El acceso y los dispositivos se cambian desde un dispositivo con llave de acceso.',
      offTitle: 'El acceso está desactivado', offText: 'Ahora el panel se abre sin entrar: no hace falta entrar.', offGo: 'Abrir el panel', offCode: 'Tengo un código para este dispositivo',
      goingTitle: 'Has entrado', goingText: 'Abriendo el panel…',
      failTitle: 'Sin conexión con el panel', failText: 'La página de acceso no recibió respuesta. Comprueba la red y vuelve a intentarlo.', retry: 'Reintentar',
      cancelled: 'La solicitud se canceló o caducó. Puedes intentarlo de nuevo.', generic: 'No ha funcionado. Inténtalo de nuevo.',
      offline: 'Sin conexión con el panel. Comprueba la red y vuelve a intentarlo.', codeShort: 'Introduce los 8 dígitos del código.',
      known: 'Este dispositivo ya tiene una llave de acceso: entra con ella.',
      whyBrowser: 'Este navegador no admite llaves de acceso: entra con un código.',
      whyInsecure: 'Las llaves de acceso solo funcionan en una dirección segura (https): entra con un código.',
      whyIp: 'Las llaves de acceso no están disponibles: el panel se abrió por una dirección IP y la llave necesita el nombre del servidor. Entra con un código.',
      whyHost: 'Las llaves de acceso solo funcionan en la dirección principal del panel. Ábrelo allí o entra con un código.',
      dev_phone: 'Teléfono', dev_tablet: 'Tableta', dev_computer: 'Ordenador',
    },
  };
  /** The language chosen in the panel on this device (its cookie), else the first of the browser's languages the page has words for; English when none. */
  const LANG = (() => {
    const kept = /(?:^|; )agentverse_lang=([a-z]{2})(?:;|$)/.exec(document.cookie || '');
    const list = [kept ? kept[1] : ''].concat(navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || '']);
    for (const l of list) { const p = String(l || '').toLowerCase().slice(0, 2); if (Object.prototype.hasOwnProperty.call(WORDS, p)) return p; }
    return 'en';
  })();
  /** The kind of this device, for the words and the default name: a guess from the user agent. */
  const KIND = (() => {
    const ua = navigator.userAgent || '';
    const touchMac = /Macintosh/.test(ua) && (navigator.maxTouchPoints || 0) > 1;
    if (/iPad|Tablet|PlayBook|Silk/i.test(ua) || touchMac || (/Android/i.test(ua) && !/Mobile/i.test(ua))) return 'tablet';
    const hint = navigator.userAgentData && typeof navigator.userAgentData.mobile === 'boolean' ? navigator.userAgentData.mobile : null;
    if (hint === true || /Mobi|iPhone|iPod|Android/i.test(ua)) return 'phone';
    return 'computer';
  })();
  const W = WORDS[LANG];
  function t(key, params) {
    const own = (d) => d[key + '_' + KIND] !== undefined ? d[key + '_' + KIND] : d[key];
    const s = own(W) !== undefined ? own(W) : own(WORDS.en) !== undefined ? own(WORDS.en) : key;
    return params ? s.replace(/\{(\w+)\}/g, (m, k) => (Object.prototype.hasOwnProperty.call(params, k) ? String(params[k]) : m)) : s;
  }
  const NAME = t('dev');

  // ---- where to go after the login: a path of this origin only ----
  /** `next`: it must start with `/`, not with `//` or `/\`, carry no control character (the address parser drops a tab or a
   *  line break, and `/<tab>/x` would become `//x` — another host), and resolve to this origin; anything else is `/agents/`. */
  function safeNext(raw) {
    const fallback = '/agents/';
    if (typeof raw !== 'string' || raw.charAt(0) !== '/' || raw.startsWith('//') || raw.startsWith('/\\')) return fallback;
    if (/[\u0000-\u001f\u007f]/.test(raw)) return fallback;
    try { if (new URL(raw, location.origin).origin !== location.origin) return fallback; } catch (e) { return fallback; }
    return raw;
  }
  const NEXT = (() => { try { return safeNext(new URLSearchParams(location.search).get('next')); } catch (e) { return '/agents/'; } })();

  /** The digits of a code as typed or pasted (`4827 1936`, `4827-1936`): at most eight. */
  const digitsOf = (v) => String(v || '').replace(/\D/g, '').slice(0, 8);
  /** A code in the address's fragment (`/login#code=12345678` — what a QR of the code will open): taken once and taken out
   *  of the address, so that it stays neither in the history nor on the screen of the address bar. */
  function takeFragment() {
    const h = location.hash || '';
    const m = /^#(?:.*&)?code=([^&]*)/.exec(h);
    if (!m) return '';
    try { history.replaceState(history.state, '', location.pathname + location.search); } catch (e) {}
    try { return digitsOf(decodeURIComponent(m[1])); } catch (e) { return digitsOf(m[1]); }
  }
  let fragmentCode = takeFragment();

  // ---- WebAuthn: the JSON forms the core speaks (base64url) ----
  const WEBAUTHN = typeof window.PublicKeyCredential === 'function' && !!navigator.credentials && typeof navigator.credentials.get === 'function' && typeof navigator.credentials.create === 'function';
  const b64 = (buf) => { const a = new Uint8Array(buf); let s = ''; for (let i = 0; i < a.length; i++) s += String.fromCharCode(a[i]); return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, ''); };
  const unb64 = (s) => Uint8Array.from(atob(String(s).replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((String(s).length + 3) % 4)), (c) => c.charCodeAt(0));
  const ids = (list) => (Array.isArray(list) ? list : []).map((c) => Object.assign({}, c, { id: unb64(c.id) }));
  const requestOptions = (o) => Object.assign({}, o, { challenge: unb64(o.challenge), allowCredentials: ids(o.allowCredentials) });
  const creationOptions = (o) => Object.assign({}, o, { challenge: unb64(o.challenge), user: Object.assign({}, o.user, { id: unb64(o.user.id) }), excludeCredentials: ids(o.excludeCredentials) });
  const registrationJson = (c) => ({ id: c.id, rawId: b64(c.rawId), type: c.type, response: { clientDataJSON: b64(c.response.clientDataJSON), attestationObject: b64(c.response.attestationObject), transports: typeof c.response.getTransports === 'function' ? c.response.getTransports() : [] } });
  const assertionJson = (c) => ({ id: c.id, rawId: b64(c.rawId), type: c.type, response: { clientDataJSON: b64(c.response.clientDataJSON), authenticatorData: b64(c.response.authenticatorData), signature: b64(c.response.signature), userHandle: c.response.userHandle ? b64(c.response.userHandle) : null } });

  // ---- the page ----
  const $ = (id) => document.getElementById(id);
  const lp = $('lp');
  const VIEWS = ['wait', 'login', 'pair', 'code', 'off', 'going', 'fail'];
  let passkeys = false;
  let busy = false;

  function words() {
    document.documentElement.lang = LANG;
    document.title = t('title');
    for (const el of document.querySelectorAll('[data-t]')) el.textContent = t(el.getAttribute('data-t'));
    for (const el of document.querySelectorAll('[data-t-label]')) el.setAttribute('aria-label', t(el.getAttribute('data-t-label')));
    const host = location.hostname || '';
    const plain = /^[\d.]+$/.test(host) || host.includes(':') || host.startsWith('[');
    $('srv').textContent = t('server', { name: plain ? host : host.split('.')[0] });
    $('srv').hidden = !host;
    $('n-pair').value = NAME;
    $('a-panel').setAttribute('href', NEXT);
  }

  /** One view at a time; the messages of the others are cleared; the heading takes the focus when the user moved. */
  function show(view, focus) {
    for (const v of VIEWS) $('v-' + v).hidden = v !== view;
    lp.dataset.state = view;
    for (const m of document.querySelectorAll('.msg')) say(m, '');
    if (focus) { const h = $('v-' + view).querySelector('h1'); if (h) h.focus({ preventScroll: true }); }
  }
  function say(el, text, tone) { el.textContent = text || ''; el.className = 'msg' + (text && tone ? ' ' + tone : ''); }

  /** While a request or a ceremony runs nothing else starts: every button and field is disabled, a second tap does nothing. */
  function lock(on) {
    busy = on;
    for (const el of lp.querySelectorAll('button, input')) el.disabled = on;
    lp.setAttribute('aria-busy', on ? 'true' : 'false');
  }
  async function guarded(msg, run) {
    if (busy) return;
    lock(true); say(msg, '');
    let away = false;
    try { away = await run(msg); } catch (e) { say(msg, t('generic'), 'bad'); }
    finally { if (!away) lock(false); }
  }

  async function post(path, body) {
    let r;
    try { r = await fetch(path, { method: 'POST', credentials: 'same-origin', cache: 'no-store', headers: { 'content-type': 'application/json', accept: 'application/json' }, body: JSON.stringify(body || {}) }); }
    catch (e) { return { status: 0, body: null }; }
    let j = null; try { j = await r.json(); } catch (e) {}
    return { status: r.status, body: j && typeof j === 'object' ? j : null };
  }
  /** The server's own words for a refusal when it sent some (Russian, as the core writes them); a generic line otherwise. */
  function refusal(res) {
    if (!res || res.status === 0) return t('offline');
    const e = res.body && typeof res.body.error === 'string' ? res.body.error.trim() : '';
    return e && !/^[A-Za-z0-9_.-]+$/.test(e) ? e.slice(0, 600) : t('generic');
  }
  /** A ceremony the browser ended: cancelled (or timed out) — one quiet line, nothing else. */
  function ceremonyFailed(msg, e) {
    const name = e && e.name;
    if (name === 'NotAllowedError' || name === 'AbortError') say(msg, t('cancelled'), 'quiet');
    else if (name === 'InvalidStateError') say(msg, t('known'), 'bad');
    else if (name === 'SecurityError') say(msg, t('whyHost'), 'bad');
    else say(msg, t('generic'), 'bad');
  }

  function go() {
    show('going', false);
    location.replace(NEXT);
    return true;
  }
  /** A session was made by a ceremony here: the apps' guard against bouncing between them and this page starts anew
   *  (agents/ui and desktop `api.ts`, the same key), and the page goes on. */
  function arrived() {
    try { sessionStorage.removeItem('cloudos.login.sent'); } catch (e) {}
    return go();
  }

  async function login(msg) {
    const b = await post('/api/auth/login/begin');
    if (b.status !== 200 || !b.body || !b.body.options) { say(msg, refusal(b), 'bad'); return false; }
    let c;
    try { c = await navigator.credentials.get({ publicKey: requestOptions(b.body.options) }); } catch (e) { ceremonyFailed(msg, e); return false; }
    if (!c) { say(msg, t('cancelled'), 'quiet'); return false; }
    const f = await post('/api/auth/login/finish', { credential: assertionJson(c) });
    if (f.status === 200) return arrived();
    say(msg, refusal(f), 'bad');
    return false;
  }

  async function pair(msg) {
    const code = digitsOf($('c-pair').value);
    if (code.length !== 8) { say(msg, t('codeShort'), 'bad'); return false; }
    const name = $('n-pair').value.trim() || NAME;
    const b = await post('/api/auth/pair/begin', { code });
    if (b.status !== 200 || !b.body || !b.body.options || typeof b.body.ticket !== 'string') { say(msg, refusal(b), 'bad'); return false; }
    let c;
    try { c = await navigator.credentials.create({ publicKey: creationOptions(b.body.options) }); } catch (e) { ceremonyFailed(msg, e); return false; }
    if (!c) { say(msg, t('cancelled'), 'quiet'); return false; }
    const f = await post('/api/auth/pair/finish', { ticket: b.body.ticket, name, credential: registrationJson(c) });
    if (f.status === 200) return arrived();
    say(msg, refusal(f), 'bad');
    return false;
  }

  async function plain(msg) {
    const code = digitsOf($('c-code').value);
    if (code.length !== 8) { say(msg, t('codeShort'), 'bad'); return false; }
    const f = await post('/api/auth/pair/plain', { code, name: NAME });
    if (f.status === 200) return arrived();
    say(msg, refusal(f), 'bad');
    return false;
  }

  // ---- the code: one field, eight cells; both screens with a code keep the same digits ----
  const renders = [];
  function bindCode(input) {
    const cells = input.nextElementSibling;
    const boxes = [];
    for (let i = 0; i < 8; i++) {
      if (i === 4) { const s = document.createElement('span'); s.className = 'sep'; cells.append(s); }
      const c = document.createElement('span'); c.className = 'cell'; cells.append(c); boxes.push(c);
    }
    const render = () => {
      const d = input.value; const cur = d.length >= 8 ? 7 : d.length;
      boxes.forEach((b, i) => { b.textContent = i < d.length ? d[i] : '·'; b.classList.toggle('e', i >= d.length); b.classList.toggle('cur', i === cur); });
    };
    input.addEventListener('input', () => { const d = digitsOf(input.value); setCode(d); });
    renders.push(() => render());
    render();
  }
  function setCode(d) {
    for (const id of ['c-pair', 'c-code']) { const el = $(id); if (el.value !== d) el.value = d; }
    for (const r of renders) r();
  }

  function whyText(s) {
    if (!window.isSecureContext) return t('whyInsecure');
    if (!WEBAUTHN) return t('whyBrowser');
    return s && s.passkeys && s.passkeys.reason === 'ip_host' ? t('whyIp') : t('whyHost');
  }

  async function state() {
    try {
      const r = await fetch('/api/auth/state', { credentials: 'same-origin', cache: 'no-store', headers: { accept: 'application/json' } });
      if (!r.ok) return null;
      const j = await r.json();
      return j && typeof j === 'object' ? j : null;
    } catch (e) { return null; }
  }

  /** The state is read and the page shows a view to log in by (not "already logged in"). */
  let ready = false;
  async function boot() {
    ready = false;
    lock(false);
    show('wait', false);
    const s = await state();
    if (!s) { show('fail', false); return; }
    if (s.logged_in === true) { go(); return; }
    passkeys = WEBAUTHN && !!s.passkeys && s.passkeys.available === true;
    $('why').textContent = passkeys ? '' : whyText(s);
    $('why').hidden = passkeys;
    $('l-code').hidden = !passkeys;
    // where passkeys work, the code alone takes only a code issued on the server for a device without a key; where
    // they do not, the view stays as it was
    $('code-title').textContent = t(passkeys ? 'codeTitleKey' : 'codeTitle');
    $('code-text').textContent = t(passkeys ? 'codeTextKey' : 'codeText');
    $('code-cmd').hidden = !passkeys;
    ready = true;
    if (fragmentCode && !$('c-code').value) setCode(fragmentCode);
    if (fragmentCode) { fragmentCode = ''; show(passkeys ? 'pair' : 'code', false); return; }
    if (s.mode === 'off') { show('off', false); return; }
    show(passkeys ? 'login' : 'code', false);
  }

  words();
  bindCode($('c-pair'));
  bindCode($('c-code'));
  $('b-login').addEventListener('click', () => guarded($('m-login'), login));
  $('f-pair').addEventListener('submit', (e) => { e.preventDefault(); guarded($('m-pair'), pair); });
  $('f-code').addEventListener('submit', (e) => { e.preventDefault(); guarded($('m-code'), plain); });
  $('b-retry').addEventListener('click', () => { if (!busy) boot(); });
  for (const el of document.querySelectorAll('[data-go]')) {
    el.addEventListener('click', () => {
      if (busy) return;
      const to = el.getAttribute('data-go');
      show(to === 'have-code' ? (passkeys ? 'pair' : 'code') : to, true);
    });
  }
  // a page the browser kept and shows again (Back after the login): ask again — it may be logged in by now
  window.addEventListener('pageshow', (e) => { if (e.persisted) boot(); });
  // a second `#code=` link opened where the page is already shown changes only the fragment: take it as the first one was
  //  — at once when the page shows a view, else when it does
  window.addEventListener('hashchange', () => {
    const c = takeFragment();
    if (!c) return;
    fragmentCode = c;
    if (!ready || busy) return;
    fragmentCode = '';
    setCode(c);
    show(passkeys ? 'pair' : 'code', true);
  });
  boot();
})();
