import { defineMessages } from '../define';

// A bot's workers on any engine installed in the workspace, as a chat opened through "+" (`worker_any`) — the switch over the
// engines of the workers in the bot's form, what it means and the engines it means now, and which of them a worker gets when the bot
// names none. Off — the ticked engines only, the checklist (workers.ts `wk.f.*`). The engines' names as they are.
export default defineMessages({
  en: {
    'wk.any.label': 'Any installed engine',
    'wk.any.on': 'The bot starts workers on any engine installed in the workspace — like a chat through “+”. Now: {list}.',
    'wk.any.off': 'Only the ones ticked below.',
    'wk.any.first': 'If the bot names no engine',
  },
  ru: {
    'wk.any.label': 'Любой установленный движок',
    'wk.any.on': 'Бот запускает исполнителей на любом движке, установленном в рабочем месте, — как чат через «+». Сейчас: {list}.',
    'wk.any.off': 'Только отмеченные ниже.',
    'wk.any.first': 'Если бот не назвал движок',
  },
  uk: {
    'wk.any.label': 'Будь-який встановлений рушій',
    'wk.any.on': 'Бот запускає виконавців на будь-якому рушії, встановленому в робочому місці, — як чат через «+». Зараз: {list}.',
    'wk.any.off': 'Лише позначені нижче.',
    'wk.any.first': 'Якщо бот не назвав рушій',
  },
  es: {
    'wk.any.label': 'Cualquier motor instalado',
    'wk.any.on': 'El bot pone en marcha ejecutores en cualquier motor instalado en el puesto de trabajo — como un chat con «+». Ahora: {list}.',
    'wk.any.off': 'Solo los marcados abajo.',
    'wk.any.first': 'Si el bot no nombra un motor',
  },
});
