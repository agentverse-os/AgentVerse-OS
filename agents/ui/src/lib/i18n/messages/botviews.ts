import { defineMessages } from '../define';

// The views of a bot in its section (botViews.ts, ViewTabs.svelte): the row under the bot's head — "Chat · Files · Work N · Memory ·
// Settings" (the chat and the files are the conversation's own words, `agents.tab*`) —, the number of "Work" in words for a hint and a
// screen reader (the bot's workers), the bot's views in a worker's row named as the bot's, the panels beside the conversation: their
// titles, "wider", "narrower", "remove", and the menu of what is pinned.
export default defineMessages({
  en: {
    'bots.v.row': 'Views of the bot', 'bots.v.work': 'Work', 'bots.v.memory': 'Memory', 'bots.v.settings': 'Settings',
    'bots.v.workN': 'Work, workers: {n}', 'bots.v.botWorkN': 'The bot’s work, workers: {n}',
    'bots.v.chatN': 'Chat, new: {n}', 'bots.v.chatWaits': 'Chat, waits for your decision',
    'bots.v.bot.work': 'The bot’s work', 'bots.v.bot.memory': 'The bot’s memory', 'bots.v.bot.settings': 'The bot’s settings',
    'bots.panes': 'Panels next to the conversation',
    'bots.pane.wider': 'Panel «{name}»: wider', 'bots.pane.narrower': 'Panel «{name}»: narrower', 'bots.pane.unpin': 'Put the panel «{name}» back among the tabs',
    'bots.pane.widerShort': 'Wider', 'bots.pane.narrowerShort': 'Narrower', 'bots.pane.unpinShort': 'Back to the tabs',
  },
  ru: {
    'bots.v.row': 'Виды бота', 'bots.v.work': 'Работа', 'bots.v.memory': 'Память', 'bots.v.settings': 'Настройки',
    'bots.v.workN': 'Работа, исполнителей: {n}', 'bots.v.botWorkN': 'Работа бота, исполнителей: {n}',
    'bots.v.chatN': 'Чат, новых: {n}', 'bots.v.chatWaits': 'Чат, ждёт вашего решения',
    'bots.v.bot.work': 'Работа бота', 'bots.v.bot.memory': 'Память бота', 'bots.v.bot.settings': 'Настройки бота',
    'bots.panes': 'Панели рядом с беседой',
    'bots.pane.wider': 'Панель «{name}»: шире', 'bots.pane.narrower': 'Панель «{name}»: уже', 'bots.pane.unpin': 'Убрать панель «{name}» во вкладки',
    'bots.pane.widerShort': 'Шире', 'bots.pane.narrowerShort': 'Уже', 'bots.pane.unpinShort': 'Убрать во вкладки',
  },
  uk: {
    'bots.v.row': 'Види бота', 'bots.v.work': 'Робота', 'bots.v.memory': 'Пам’ять', 'bots.v.settings': 'Налаштування',
    'bots.v.workN': 'Робота, виконавців: {n}', 'bots.v.botWorkN': 'Робота бота, виконавців: {n}',
    'bots.v.chatN': 'Чат, нових: {n}', 'bots.v.chatWaits': 'Чат, чекає вашого рішення',
    'bots.v.bot.work': 'Робота бота', 'bots.v.bot.memory': 'Пам’ять бота', 'bots.v.bot.settings': 'Налаштування бота',
    'bots.panes': 'Панелі поруч із бесідою',
    'bots.pane.wider': 'Панель «{name}»: ширше', 'bots.pane.narrower': 'Панель «{name}»: вужче', 'bots.pane.unpin': 'Прибрати панель «{name}» у вкладки',
    'bots.pane.widerShort': 'Ширше', 'bots.pane.narrowerShort': 'Вужче', 'bots.pane.unpinShort': 'Прибрати у вкладки',
  },
  es: {
    'bots.v.row': 'Vistas del bot', 'bots.v.work': 'Trabajo', 'bots.v.memory': 'Memoria', 'bots.v.settings': 'Ajustes',
    'bots.v.workN': 'Trabajo, ejecutores: {n}', 'bots.v.botWorkN': 'Trabajo del bot, ejecutores: {n}',
    'bots.v.chatN': 'Chat, nuevos: {n}', 'bots.v.chatWaits': 'Chat, espera tu decisión',
    'bots.v.bot.work': 'Trabajo del bot', 'bots.v.bot.memory': 'Memoria del bot', 'bots.v.bot.settings': 'Ajustes del bot',
    'bots.panes': 'Paneles junto a la conversación',
    'bots.pane.wider': 'Panel «{name}»: más ancho', 'bots.pane.narrower': 'Panel «{name}»: más estrecho', 'bots.pane.unpin': 'Devolver el panel «{name}» a las pestañas',
    'bots.pane.widerShort': 'Más ancho', 'bots.pane.narrowerShort': 'Más estrecho', 'bots.pane.unpinShort': 'A las pestañas',
  },
});
