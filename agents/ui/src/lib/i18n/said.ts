// What the app has to know in every language: the words of a service, the marks it and the agents leave in a text, and what is said to a
// microphone. A service gives the English of an error beside the shown one (`en`: api.ts `told`), and the English is what is known here. The
// Russian beside it is of a service from before the languages, and of the records it has left: they stay readable.
// scripts/said-check.mjs holds the English of `SERVICE` to the texts the services say (their i18n/*.json).

/** A workspace that does not run; the adapter or the workspace that gave no answer of its own */
export const WS_DOWN = /^workspace \S+ (?:is not running|не запущен)/;
export const WS_SILENT = /^(?:agentd|workspace|у workspace)(?!\p{L})/u;
/** … not counting a refusal the adapter gave itself (`agentd: 402 — …`) */
export const WS_NO_WORD = /^(?:agentd|workspace|у workspace) /;
/** The adapter's own refusal, handed on by the core with its number — or an answer too big to hand on */
export const ADAPTER_SAID = /^agentd: (?:[45]\d\d — |the answer is over the limit|ответ больше предела)/;
export const IS_DIR = /^(?:this is a directory|это каталог)/;
/** The limits of a sign-in: why there are none (cloudd limits.rs `MSG_…`). `again` — the word every error of a dead sign-in carries */
export const LIMITS = {
  handed: ['the engine in the workspace will refresh the token on its next turn', 'токен обновит движок в рабочем месте при следующем ходе'],
  shared: ['several workspaces share this sign-in — the core will renew it, usually within a minute', 'вход держат несколько рабочих мест — его продлит ядро, обычно в течение минуты'],
  unknown: ['the sign-in state is unknown — check the sign-in', 'состояние входа неизвестно — проверьте вход'],
  again: ['sign in again', 'войдите'],
};
/** The phrases of the services the app knows an error by: each is in a text of theirs, or begins one */
export const SERVICE = ['is not running', 'agentd does not answer', 'agentd: the answer is over the limit', 'this is a directory', ...[LIMITS.handed, LIMITS.shared, LIMITS.unknown, LIMITS.again].map((l) => l[0])];

/** The field of the bot's form a refusal is about, by its words: a service from before the field was named beside them. In this order */
export const BOT_WORDS: [RegExp, string][] = [
  [/дел сразу|max_threads/, 'threads'], [/движ.*исполнител|исполнител.*движ|worker_engines/, 'workerEngines'], [/бюджет|budget/, 'budget'], [/аватар|avatar|рисун|картин|picture|image/, 'avatar'],
  [/движ|engine|диспетчер|аккаунт|account|^модель( —| не может)/, 'engine'], [/уже есть|уже занят|already/, 'name'], [/место работы|путь|каталог|place|directory/, 'advanced'], [/рабоч|workspace|проект|project|agentd/, 'workspace'],
  [/имя|имени|назван|name/, 'name'], [/личност|soul/, 'soul'], [/исполнител|worker|max_workers/, 'workers'], [/режим|mode/, 'mode'], [/роль|role/, 'role'], [/модел|model|усили|effort/, 'advanced'],
];
/** … which of the three sums */
export const BUDGET_WORDS: [RegExp, string][] = [[/бюджет на задачу|budget_task/i, 'budget_task_usd'], [/бюджет (?:чата|разговора)|budget_thread/i, 'budget_thread_usd'], [/бюджет на день|budget_day/i, 'budget_day_usd']];
/** The kind of a refusal of a job's form, and its field, by how the words begin: a service from before it named the kind itself */
export const JOB_WORDS: [string, string, string][] = [
  ['название задания — одна строка', 'too_long', 'text'], ['расписание не срабатывает ни разу', 'never', 'schedule'], ['расписание — cron', 'bad_schedule', 'schedule'],
  ['расписание задания — не чаще', 'too_often', 'schedule'], ['срок — дата и время', 'bad_time', 'at'], ['срок уже прошёл', 'past', 'at'], ['срок — не дальше', 'too_far', 'at'],
  ['у бота уже', 'limit', 'form'], ['у ботов рабочего места уже', 'limit', 'form'], ['у главного чата бота нет ни одного канала', 'no_channel', 'result_to'], ['у общего чата бота нет ни одного канала', 'no_channel', 'result_to'], ['нет такого задания', 'no_job', 'form'],
];

/** The first line of the note about the report box, and of the skills that go before a message: the feed folds them away. What is written now is the first */
export const REPORTS_HEADS = ['# Reports to the owner', '# Отчёты владельцу'];
export const SKILLS_HEADS = ['# Skills (how to do recurring work)', '# Навыки (как делать повторяющуюся работу)'];
/** The line a worker's result begins at */
export const RESULT_HEAD = /(^|\n)(?:result|итог):\s*\n/;
/** Two words with a slash between them that are no path */
export const SLASHED = 'или\\/и|и\\/или|або\\/і|і\\/або|o\\/y|y\\/o|км\\/ч|км\\/год|km\\/h';

/** "@all": each of them always good — a message may wait for the network and the language change meanwhile. The service takes the `@` off the same before a bot reads them (roomtext.rs `EVERY`) */
export const EVERY = ['all', 'все', 'всі', 'todos'];
/** "and" between two names */
export const AND = '(?:и|й|та|і|and|y|e|&|\\+)';

/** What is said to the microphone instead of a text: a phrase that is a command, whole */
export const COMMANDS: Record<'send' | 'stop' | 'allow' | 'deny' | 'clear' | 'read', string[]> = {
  send: ['send', 'send it', 'отправь', 'отправить', 'отправляй', 'надішли', 'надіслати', 'відправ', 'відправити', 'envía', 'envia', 'enviar', 'envíalo'],
  stop: ['stop', 'stop it', 'стоп', 'останови', 'остановить', 'прерви', 'прервать', 'зупини', 'зупинити', 'перерви', 'перервати', 'para', 'detén', 'detente', 'detener'],
  allow: ['allow', 'allow it', 'yes allow', 'разреши', 'разрешить', 'разрешаю', 'да разреши', 'дозволь', 'дозволити', 'дозволяю', 'так дозволь', 'permite', 'permitir', 'permítelo', 'sí permite'],
  deny: ['deny', 'deny it', 'reject', 'запрети', 'запретить', 'отклони', 'отклонить', 'заборони', 'заборонити', 'відхили', 'відхилити', 'deniega', 'denegar', 'rechaza', 'rechazar'],
  clear: ['clear', 'clear it', 'очисти', 'очистить', 'очисти поле', 'очистить поле', 'очистити', 'очистити поле', 'borra', 'borrar', 'limpia', 'limpiar', 'limpia el campo'],
  read: ['read it', 'read the reply', 'read aloud', 'озвучь', 'озвучить', 'прочитай', 'прочитай ответ', 'прочитать ответ', 'озвуч', 'озвучити', 'прочитай відповідь', 'прочитати відповідь', 'lee', 'léelo', 'lee la respuesta', 'leer la respuesta'],
};
export const PLEASE = 'пожалуйста|please|будь ласка|por favor';
/** "text: …" — what follows is text, whatever it says; "new chat in …" — the name of a workspace follows */
export const TEXT_SAID = /^(?:текст|text|texto)\s*[:：]\s*(.+)$/is;
export const NEW_IN = /^(?:нов(?:ая|ую|ый) (?:беседа|беседу|чат|тред|сессия|сессию) (?:в|во)|нов(?:а|у|ий) (?:розмова|розмову|чат|тред|сесія|сесію) (?:в|у)|new (?:thread|session|chat) in|nuev[oa] (?:chat|hilo|conversación|sesión) en) (.+)$/u;
/** A name heard in Cyrillic, in Latin letters */
export const LATIN: Record<string, string> = { а: 'a', б: 'b', в: 'v', г: 'g', д: 'd', е: 'e', ё: 'e', ж: 'zh', з: 'z', и: 'i', й: 'j', к: 'k', л: 'l', м: 'm', н: 'n', о: 'o', п: 'p', р: 'r', с: 's', т: 't', у: 'u', ф: 'f', х: 'h', ц: 'c', ч: 'ch', ш: 'sh', щ: 'sch', ъ: '', ы: 'y', ь: '', э: 'e', ю: 'yu', я: 'ya', і: 'i', ї: 'i', є: 'e', ґ: 'g' };
