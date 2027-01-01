import { defineMessages } from '../define';

// The bot's workers in sight: the line "Workers" over the field of the bot's chat — its counts in the order "waiting for you · failed · at the limit ·
// paused · working", the presses of a row, "Stop all" —, and the two groups of the block of "Work", "Now" and "Finished". What works and what fell is
// counted in the words of the shelf (`sa.c.working`, `sa.c.failed`), a worker at its limit — in the word of its line (`wk.state.limit`).
export default defineMessages({
  en: {
    'wd.title': 'Workers',
    'wd.c.waiting.one': '{n} waits for you', 'wd.c.waiting.few': '{n} wait for you', 'wd.c.waiting.many': '{n} wait for you', 'wd.c.waiting.other': '{n} wait for you',
    'wd.c.limit.one': '{n} at its limit', 'wd.c.limit.few': '{n} at their limit', 'wd.c.limit.many': '{n} at their limit', 'wd.c.limit.other': '{n} at their limit',
    'wd.c.held.one': '{n} on hold', 'wd.c.held.few': '{n} on hold', 'wd.c.held.many': '{n} on hold', 'wd.c.held.other': '{n} on hold',
    'wd.s.waiting': 'waits for you', 'wd.s.held': 'on hold', 'wd.failed': 'failed', 'wd.engines': 'Engines: {list}',
    'wd.open': 'Open the worker’s chat', 'wd.show': 'Show', 'wd.showOf': 'Show what «{name}» asks',
    'wd.clear': 'Remove from the line', 'wd.clearOf': 'Remove «{name}» from the line',
    'wd.foot': 'A name opens the worker’s chat. All {n} are in “Work”.',
    'wd.stopAll': 'Stop all', 'wd.stopAllSure': 'Stop the workers at work ({n})? The bot’s own turn goes on.',
    'wd.stoppedAll': 'The workers are stopped', 'wd.stoppedPart': 'Stopped {done} of {n}: {why}', 'wd.stopped': 'Stopped: {name}', 'wd.stopFailed': 'Not stopped: {why}',
    'wd.now': 'Now', 'wd.done': 'Finished', 'wd.nowNone': 'Nobody works now',
  },
  ru: {
    'wd.title': 'Исполнители',
    'wd.c.waiting.one': '{n} ждёт вас', 'wd.c.waiting.few': '{n} ждут вас', 'wd.c.waiting.many': '{n} ждут вас', 'wd.c.waiting.other': '{n} ждут вас',
    'wd.c.limit.one': '{n} на лимите', 'wd.c.limit.few': '{n} на лимите', 'wd.c.limit.many': '{n} на лимите', 'wd.c.limit.other': '{n} на лимите',
    'wd.c.held.one': '{n} приостановлен', 'wd.c.held.few': '{n} приостановлены', 'wd.c.held.many': '{n} приостановлены', 'wd.c.held.other': '{n} приостановлены',
    'wd.s.waiting': 'ждёт вас', 'wd.s.held': 'приостановлен', 'wd.failed': 'упал', 'wd.engines': 'Движки: {list}',
    'wd.open': 'Открыть чат исполнителя', 'wd.show': 'Показать', 'wd.showOf': 'Показать, что просит «{name}»',
    'wd.clear': 'Убрать из строки', 'wd.clearOf': 'Убрать «{name}» из строки',
    'wd.foot': 'Название открывает чат исполнителя. Все {n} — в «Работе».',
    'wd.stopAll': 'Остановить всех', 'wd.stopAllSure': 'Остановить работающих исполнителей ({n})? Ход самого бота не остановится.',
    'wd.stoppedAll': 'Исполнители остановлены', 'wd.stoppedPart': 'Остановлено {done} из {n}: {why}', 'wd.stopped': 'Остановлен: {name}', 'wd.stopFailed': 'Не остановлен: {why}',
    'wd.now': 'Сейчас', 'wd.done': 'Закончили', 'wd.nowNone': 'Сейчас никто не работает',
  },
  uk: {
    'wd.title': 'Виконавці',
    'wd.c.waiting.one': '{n} чекає на вас', 'wd.c.waiting.few': '{n} чекають на вас', 'wd.c.waiting.many': '{n} чекають на вас', 'wd.c.waiting.other': '{n} чекають на вас',
    'wd.c.limit.one': '{n} на ліміті', 'wd.c.limit.few': '{n} на ліміті', 'wd.c.limit.many': '{n} на ліміті', 'wd.c.limit.other': '{n} на ліміті',
    'wd.c.held.one': '{n} призупинено', 'wd.c.held.few': '{n} призупинено', 'wd.c.held.many': '{n} призупинено', 'wd.c.held.other': '{n} призупинено',
    'wd.s.waiting': 'чекає на вас', 'wd.s.held': 'призупинено', 'wd.failed': 'впав', 'wd.engines': 'Рушії: {list}',
    'wd.open': 'Відкрити чат виконавця', 'wd.show': 'Показати', 'wd.showOf': 'Показати, що просить «{name}»',
    'wd.clear': 'Прибрати з рядка', 'wd.clearOf': 'Прибрати «{name}» з рядка',
    'wd.foot': 'Назва відкриває чат виконавця. Усі {n} — у «Роботі».',
    'wd.stopAll': 'Зупинити всіх', 'wd.stopAllSure': 'Зупинити виконавців, що працюють ({n})? Хід самого бота не зупиниться.',
    'wd.stoppedAll': 'Виконавців зупинено', 'wd.stoppedPart': 'Зупинено {done} з {n}: {why}', 'wd.stopped': 'Зупинено: {name}', 'wd.stopFailed': 'Не зупинено: {why}',
    'wd.now': 'Зараз', 'wd.done': 'Завершили', 'wd.nowNone': 'Зараз ніхто не працює',
  },
  es: {
    'wd.title': 'Ejecutores',
    'wd.c.waiting.one': '{n} te espera', 'wd.c.waiting.few': '{n} te esperan', 'wd.c.waiting.many': '{n} te esperan', 'wd.c.waiting.other': '{n} te esperan',
    'wd.c.limit.one': '{n} en su límite', 'wd.c.limit.few': '{n} en su límite', 'wd.c.limit.many': '{n} en su límite', 'wd.c.limit.other': '{n} en su límite',
    'wd.c.held.one': '{n} en pausa', 'wd.c.held.few': '{n} en pausa', 'wd.c.held.many': '{n} en pausa', 'wd.c.held.other': '{n} en pausa',
    'wd.s.waiting': 'te espera', 'wd.s.held': 'en pausa', 'wd.failed': 'falló', 'wd.engines': 'Motores: {list}',
    'wd.open': 'Abrir el chat del ejecutor', 'wd.show': 'Mostrar', 'wd.showOf': 'Mostrar lo que pide «{name}»',
    'wd.clear': 'Quitar de la línea', 'wd.clearOf': 'Quitar «{name}» de la línea',
    'wd.foot': 'El nombre abre el chat del ejecutor. Los {n} están en «Trabajo».',
    'wd.stopAll': 'Detener a todos', 'wd.stopAllSure': '¿Detener a los ejecutores que trabajan ({n})? El turno del propio bot continúa.',
    'wd.stoppedAll': 'Ejecutores detenidos', 'wd.stoppedPart': 'Detenidos {done} de {n}: {why}', 'wd.stopped': 'Detenido: {name}', 'wd.stopFailed': 'No se detuvo: {why}',
    'wd.now': 'Ahora', 'wd.done': 'Terminaron', 'wd.nowNone': 'Ahora no trabaja nadie',
  },
});
