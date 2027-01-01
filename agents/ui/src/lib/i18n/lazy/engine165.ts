import { defineMessages } from '../define';

// A bot's new engine: the question asked in its main chat (BotEngineAsk.svelte) and what came of the change for that chat — in the form, in "Work", over the
// field (botEnginePart.ts). Rare words: they come with their part of the app (botEngine.svelte.ts), not with its start.
export default defineMessages({
  en: {
    'eng.ask.title': 'Move {bot} to {engine}?', 'eng.ask.what': 'The main chat, new chats and the bot’s jobs go to {engine}{model}. The chats open next to it stay on their engines.', 'eng.ask.stays': 'The memory, the personality and the settings of the bot do not change.', 'eng.ask.go': 'Move',
    'eng.b.will': 'The main chat goes to {engine} with its next message and gets a recap; the chats open next to it stay on their engines. The bot’s memory stays.',
    'eng.b.message': 'The main chat goes to {to} with its next message.', 'eng.b.now': 'The main chat is on {to} already.', 'eng.b.none': 'The bot has no main chat yet: it begins on {to}.', 'eng.b.pending': 'The main chat is being moved to {to}.',
    'eng.b.workspace': 'The workspace is stopped: once it runs, the main chat goes to {to} with its next message.', 'eng.b.stays': 'The workspace is stopped: the main chat stays on {to}.', 'eng.b.kept': 'The bot’s settings are not in the workspace yet: the main chat stays on {to}.', 'eng.b.settings': 'The bot’s settings are not in the workspace yet: the main chat goes to {to} after that.',
    'eng.b.adapter': 'The workspace’s agent cannot change the engine of a chat yet: the main chat goes to {to} after its update — update the workspace. A new main chat begins on {to} at once.',
    'eng.b.core': 'The platform cannot change the engine of a chat yet: the main chat goes to {to} after its update — update the platform. A new main chat begins on {to} at once.',
    'eng.b.again': 'The main chat is not on {to} yet: {why}. I will try again.', 'eng.b.again0': 'The main chat is not on {to} yet. I will try again.', 'eng.b.refused': 'The main chat stayed on {from}: {why}.', 'eng.b.refused0': 'The main chat stayed on {from}.',
  },
  ru: {
    'eng.ask.title': 'Перевести {bot} на {engine}?', 'eng.ask.what': 'Главный чат, новые чаты и задания бота пойдут на {engine}{model}. Чаты, открытые рядом, останутся на своих движках.', 'eng.ask.stays': 'Память, личность и настройки бота не меняются.', 'eng.ask.go': 'Перевести',
    'eng.b.will': 'Главный чат перейдёт на {engine} со следующим сообщением и получит пересказ; чаты, открытые рядом с ним, останутся на своих движках. Память бота остаётся.',
    'eng.b.message': 'Главный чат перейдёт на {to} со следующим сообщением.', 'eng.b.now': 'Главный чат уже на {to}.', 'eng.b.none': 'Главного чата у бота ещё нет: он начнётся на {to}.', 'eng.b.pending': 'Главный чат переводится на {to}.',
    'eng.b.workspace': 'Рабочее место остановлено: когда оно запустится, главный чат перейдёт на {to} со следующим сообщением.', 'eng.b.stays': 'Рабочее место остановлено: главный чат останется на {to}.', 'eng.b.kept': 'Настройки бота ещё не записаны в рабочее место: главный чат останется на {to}.', 'eng.b.settings': 'Настройки бота ещё не записаны в рабочее место: главный чат перейдёт на {to} после этого.',
    'eng.b.adapter': 'Агент рабочего места ещё не умеет менять движок в чате: главный чат перейдёт на {to} после его обновления — обновите рабочее место. Новый главный чат начнётся на {to} сразу.',
    'eng.b.core': 'Платформа ещё не умеет менять движок в чате: главный чат перейдёт на {to} после её обновления — обновите платформу. Новый главный чат начнётся на {to} сразу.',
    'eng.b.again': 'Главный чат ещё не на {to}: {why}. Попробую ещё раз.', 'eng.b.again0': 'Главный чат ещё не на {to}. Попробую ещё раз.', 'eng.b.refused': 'Главный чат остался на {from}: {why}.', 'eng.b.refused0': 'Главный чат остался на {from}.',
  },
  uk: {
    'eng.ask.title': 'Перевести {bot} на {engine}?', 'eng.ask.what': 'Головний чат, нові чати й завдання бота підуть на {engine}{model}. Чати, відкриті поруч, залишаться на своїх рушіях.', 'eng.ask.stays': 'Пам’ять, особистість і налаштування бота не змінюються.', 'eng.ask.go': 'Перевести',
    'eng.b.will': 'Головний чат перейде на {engine} з наступним повідомленням і отримає переказ; чати, відкриті поруч із ним, залишаться на своїх рушіях. Пам’ять бота лишається.',
    'eng.b.message': 'Головний чат перейде на {to} з наступним повідомленням.', 'eng.b.now': 'Головний чат уже на {to}.', 'eng.b.none': 'Головного чату в бота ще немає: він почнеться на {to}.', 'eng.b.pending': 'Головний чат переводиться на {to}.',
    'eng.b.workspace': 'Робоче місце зупинено: коли воно запуститься, головний чат перейде на {to} з наступним повідомленням.', 'eng.b.stays': 'Робоче місце зупинено: головний чат залишиться на {to}.', 'eng.b.kept': 'Налаштування бота ще не записано в робоче місце: головний чат залишиться на {to}.', 'eng.b.settings': 'Налаштування бота ще не записано в робоче місце: головний чат перейде на {to} після цього.',
    'eng.b.adapter': 'Агент робочого місця ще не вміє змінювати рушій у чаті: головний чат перейде на {to} після його оновлення — оновіть робоче місце. Новий головний чат почнеться на {to} одразу.',
    'eng.b.core': 'Платформа ще не вміє змінювати рушій у чаті: головний чат перейде на {to} після її оновлення — оновіть платформу. Новий головний чат почнеться на {to} одразу.',
    'eng.b.again': 'Головний чат ще не на {to}: {why}. Спробую ще раз.', 'eng.b.again0': 'Головний чат ще не на {to}. Спробую ще раз.', 'eng.b.refused': 'Головний чат залишився на {from}: {why}.', 'eng.b.refused0': 'Головний чат залишився на {from}.',
  },
  es: {
    'eng.ask.title': '¿Pasar {bot} a {engine}?', 'eng.ask.what': 'El chat principal, los chats nuevos y las tareas del bot irán a {engine}{model}. Los chats abiertos junto a él siguen en sus motores.', 'eng.ask.stays': 'La memoria, la personalidad y los ajustes del bot no cambian.', 'eng.ask.go': 'Pasar',
    'eng.b.will': 'El chat principal pasará a {engine} con su próximo mensaje y recibirá un resumen; los chats abiertos junto a él siguen en sus motores. La memoria del bot se queda.',
    'eng.b.message': 'El chat principal pasará a {to} con su próximo mensaje.', 'eng.b.now': 'El chat principal ya está en {to}.', 'eng.b.none': 'El bot aún no tiene chat principal: empezará en {to}.', 'eng.b.pending': 'El chat principal está pasando a {to}.',
    'eng.b.workspace': 'El espacio de trabajo está detenido: cuando arranque, el chat principal pasará a {to} con su próximo mensaje.', 'eng.b.stays': 'El espacio de trabajo está detenido: el chat principal seguirá en {to}.', 'eng.b.kept': 'Los ajustes del bot aún no están en el espacio de trabajo: el chat principal seguirá en {to}.', 'eng.b.settings': 'Los ajustes del bot aún no están en el espacio de trabajo: el chat principal pasará a {to} después.',
    'eng.b.adapter': 'El agente del espacio de trabajo aún no sabe cambiar el motor de un chat: el chat principal pasará a {to} tras su actualización; actualiza el espacio de trabajo. Un chat principal nuevo empieza en {to} enseguida.',
    'eng.b.core': 'La plataforma aún no sabe cambiar el motor de un chat: el chat principal pasará a {to} tras su actualización; actualiza la plataforma. Un chat principal nuevo empieza en {to} enseguida.',
    'eng.b.again': 'El chat principal aún no está en {to}: {why}. Lo intentaré de nuevo.', 'eng.b.again0': 'El chat principal aún no está en {to}. Lo intentaré de nuevo.', 'eng.b.refused': 'El chat principal siguió en {from}: {why}.', 'eng.b.refused0': 'El chat principal siguió en {from}.',
  },
});
