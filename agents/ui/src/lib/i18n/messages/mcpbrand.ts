import { defineMessages } from '../define';

// Connecting MCP servers "as AgentVerse OS" (variant B): the installation's switch, the form's box, ready-made entries, a
// server's state line, the sign-in card (its wording is the subscription sign-in's: set.loginOpen, set.loginRedirect,
// set.loginFinish, set.gateCallbackHint), and the native claude.ai connector's rule.
export default defineMessages({
  en: {
    'mcpb.master': 'Connect to services as {brand}', 'mcpb.masterHint': 'Agents of every engine act in the service under this name. One sign-in for the whole installation; the pass is kept in the core and never reaches the workspaces. Off — each engine connects and signs in by itself, under its own name.',
    'mcpb.switchedOn': 'Services are now reached as {brand}', 'mcpb.switchedOff': 'Engines now connect to services by themselves',
    'mcpb.opt': 'Connect as {brand}', 'mcpb.optHint': 'Agents of every engine reach this server through the installation, under its name.', 'mcpb.optHintOff': 'Takes effect when «Connect to services as …» above is on.',
    'mcpb.presets': 'ready-made', 'mcpb.presetAtlassian': 'Jira and Confluence', 'mcpb.registering': 'registering {brand} with the server…',
    'mcpb.as': 'as {brand}', 'mcpb.stChecking': 'checking…', 'mcpb.stNeeds': 'needs sign-in', 'mcpb.stIn': 'signed in', 'mcpb.stUnknown': 'state unknown',
    'mcpb.login': 'Sign in', 'mcpb.logout': 'Sign out', 'mcpb.title': 'Sign in to «{name}» as {brand}', 'mcpb.once': 'One sign-in for the whole installation: every workspace with this server uses it.', 'mcpb.starting': 'preparing the sign-in link…', 'mcpb.finishing': 'getting the pass…',
    'mcpb.signedIn': 'Signed in: agents reach «{name}» as {brand}', 'mcpb.loggedOut': 'Signed out of «{name}» for the whole installation',
    'mcpb.connectorWhy': 'The claude.ai connector «{connector}» may be on in this workspace too — through it the agent still writes as «Claude».', 'mcpb.connectorDeny': 'Block in every workspace', 'mcpb.connectorAllow': 'allow again', 'mcpb.connectorRemoved': 'Rule {rule} removed from the Claude Code policy of every workspace', 'mcpb.connectorDenied': 'claude.ai connector «{connector}» is blocked by the workspaces’ policy ({rule})', 'mcpb.connectorAdded': 'Rule {rule} added to the Claude Code policy of every workspace',
  },
  ru: {
    'mcpb.master': 'Подключаться к сервисам как {brand}', 'mcpb.masterHint': 'Агенты всех движков действуют в сервисе под этим именем. Вход один на всю установку; пропуск хранится в ядре и в рабочие места не попадает. Выключено — каждый движок подключается и входит сам, под своим именем.',
    'mcpb.switchedOn': 'Сервисы теперь видят {brand}', 'mcpb.switchedOff': 'Движки теперь подключаются к сервисам сами',
    'mcpb.opt': 'Подключаться как {brand}', 'mcpb.optHint': 'Агенты всех движков ходят к этому серверу через установку, под её именем.', 'mcpb.optHintOff': 'Действует, когда выше включено «Подключаться к сервисам как …».',
    'mcpb.presets': 'готовые', 'mcpb.presetAtlassian': 'Jira и Confluence', 'mcpb.registering': 'регистрирую {brand} у сервера…',
    'mcpb.as': 'как {brand}', 'mcpb.stChecking': 'проверяю…', 'mcpb.stNeeds': 'нужен вход', 'mcpb.stIn': 'вход выполнен', 'mcpb.stUnknown': 'состояние неизвестно',
    'mcpb.login': 'Войти', 'mcpb.logout': 'Выйти', 'mcpb.title': 'Вход в «{name}» как {brand}', 'mcpb.once': 'Вход один на всю установку: им пользуются все рабочие места с этим сервером.', 'mcpb.starting': 'готовлю ссылку для входа…', 'mcpb.finishing': 'получаю пропуск…',
    'mcpb.signedIn': 'Вход выполнен: агенты ходят в «{name}» как {brand}', 'mcpb.loggedOut': 'Вы вышли из «{name}» для всей установки',
    'mcpb.connectorWhy': 'В рабочем месте может быть включён коннектор claude.ai «{connector}» — через него агент по-прежнему пишет как «Claude».', 'mcpb.connectorDeny': 'Запретить во всех рабочих местах', 'mcpb.connectorAllow': 'разрешить снова', 'mcpb.connectorRemoved': 'Правило {rule} убрано из политики Claude Code всех рабочих мест', 'mcpb.connectorDenied': 'коннектор claude.ai «{connector}» запрещён политикой рабочих мест ({rule})', 'mcpb.connectorAdded': 'Правило {rule} добавлено в политику Claude Code всех рабочих мест',
  },
  uk: {
    'mcpb.master': 'Підключатися до сервісів як {brand}', 'mcpb.masterHint': 'Агенти всіх рушіїв діють у сервісі під цим іменем. Вхід один на всю установку; перепустка зберігається в ядрі й до робочих місць не потрапляє. Вимкнено — кожен рушій підключається й входить сам, під своїм іменем.',
    'mcpb.switchedOn': 'Сервіси тепер бачать {brand}', 'mcpb.switchedOff': 'Рушії тепер підключаються до сервісів самі',
    'mcpb.opt': 'Підключатися як {brand}', 'mcpb.optHint': 'Агенти всіх рушіїв ходять до цього сервера через установку, під її іменем.', 'mcpb.optHintOff': 'Діє, коли вище ввімкнено «Підключатися до сервісів як …».',
    'mcpb.presets': 'готові', 'mcpb.presetAtlassian': 'Jira і Confluence', 'mcpb.registering': 'реєструю {brand} на сервері…',
    'mcpb.as': 'як {brand}', 'mcpb.stChecking': 'перевіряю…', 'mcpb.stNeeds': 'потрібен вхід', 'mcpb.stIn': 'вхід виконано', 'mcpb.stUnknown': 'стан невідомий',
    'mcpb.login': 'Увійти', 'mcpb.logout': 'Вийти', 'mcpb.title': 'Вхід у «{name}» як {brand}', 'mcpb.once': 'Вхід один на всю установку: ним користуються всі робочі місця з цим сервером.', 'mcpb.starting': 'готую посилання для входу…', 'mcpb.finishing': 'отримую перепустку…',
    'mcpb.signedIn': 'Вхід виконано: агенти ходять у «{name}» як {brand}', 'mcpb.loggedOut': 'Ви вийшли з «{name}» для всієї установки',
    'mcpb.connectorWhy': 'У робочому місці може бути ввімкнений конектор claude.ai «{connector}» — через нього агент і далі пише як «Claude».', 'mcpb.connectorDeny': 'Заборонити в усіх робочих місцях', 'mcpb.connectorAllow': 'дозволити знову', 'mcpb.connectorRemoved': 'Правило {rule} прибрано з політики Claude Code всіх робочих місць', 'mcpb.connectorDenied': 'конектор claude.ai «{connector}» заборонено політикою робочих місць ({rule})', 'mcpb.connectorAdded': 'Правило {rule} додано до політики Claude Code всіх робочих місць',
  },
  es: {
    'mcpb.master': 'Conectarse a los servicios como {brand}', 'mcpb.masterHint': 'Los agentes de todos los motores actúan en el servicio con este nombre. Un solo inicio de sesión para toda la instalación; el pase se guarda en el núcleo y nunca llega a los workspaces. Desactivado: cada motor se conecta e inicia sesión por su cuenta, con su propio nombre.',
    'mcpb.switchedOn': 'Los servicios ahora ven {brand}', 'mcpb.switchedOff': 'Los motores ahora se conectan a los servicios por su cuenta',
    'mcpb.opt': 'Conectar como {brand}', 'mcpb.optHint': 'Los agentes de todos los motores llegan a este servidor a través de la instalación, con su nombre.', 'mcpb.optHintOff': 'Se aplica cuando arriba está activado «Conectarse a los servicios como …».',
    'mcpb.presets': 'listos', 'mcpb.presetAtlassian': 'Jira y Confluence', 'mcpb.registering': 'registrando {brand} en el servidor…',
    'mcpb.as': 'como {brand}', 'mcpb.stChecking': 'comprobando…', 'mcpb.stNeeds': 'requiere inicio de sesión', 'mcpb.stIn': 'sesión iniciada', 'mcpb.stUnknown': 'estado desconocido',
    'mcpb.login': 'Iniciar sesión', 'mcpb.logout': 'Cerrar sesión', 'mcpb.title': 'Iniciar sesión en «{name}» como {brand}', 'mcpb.once': 'Un solo inicio de sesión para toda la instalación: lo usan todos los workspaces con este servidor.', 'mcpb.starting': 'preparando el enlace de acceso…', 'mcpb.finishing': 'obteniendo el pase…',
    'mcpb.signedIn': 'Sesión iniciada: los agentes llegan a «{name}» como {brand}', 'mcpb.loggedOut': 'Sesión cerrada en «{name}» para toda la instalación',
    'mcpb.connectorWhy': 'En este workspace puede estar activo también el conector de claude.ai «{connector}»: a través de él el agente sigue escribiendo como «Claude».', 'mcpb.connectorDeny': 'Bloquear en todos los workspaces', 'mcpb.connectorAllow': 'permitir de nuevo', 'mcpb.connectorRemoved': 'Regla {rule} quitada de la política de Claude Code de todos los workspaces', 'mcpb.connectorDenied': 'el conector de claude.ai «{connector}» está bloqueado por la política de los workspaces ({rule})', 'mcpb.connectorAdded': 'Regla {rule} añadida a la política de Claude Code de todos los workspaces',
  },
});
