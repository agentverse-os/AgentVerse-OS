import { defineMessages } from '../define';

// The arrangements of the canvas (canvasBoards.ts, Boards.svelte, CanvasBy.svelte): the switch "By status · By workspace · Manual"
// in the top bar — its one button with a menu where the bar is narrow —, and the groups of "By status" named after the words the app
// says of such a state (`st.*`). "Stopped": what is not alive — a conversation with no process, a terminal that ended, a card whose
// workspace is not reached (stopped, its agentd not answering, gone); the word fits all three, "Finished" (`st.exited`) did not fit
// the last, and beside "Ready" it read alike.
export default defineMessages({
  en: {
    'cv.by': 'Arrange the canvas', 'cv.pick': 'Arrange the canvas: {by}',
    'cv.by.status': 'By status', 'cv.by.ws': 'By workspace', 'cv.by.own': 'Manual',
    'cv.lane.waiting': 'Waiting for you', 'cv.lane.working': 'Working', 'cv.lane.background': 'In the background', 'cv.lane.ready': 'Ready',
    'cv.lane.failed': 'Failed', 'cv.lane.term': 'In the terminal', 'cv.lane.stopped': 'Stopped',
  },
  ru: {
    'cv.by': 'Как разложить холст', 'cv.pick': 'Как разложить холст: {by}',
    'cv.by.status': 'По статусу', 'cv.by.ws': 'По местам', 'cv.by.own': 'Вручную',
    'cv.lane.waiting': 'Ждут вас', 'cv.lane.working': 'Работают', 'cv.lane.background': 'В фоне', 'cv.lane.ready': 'Готовы',
    'cv.lane.failed': 'Упали', 'cv.lane.term': 'В терминале', 'cv.lane.stopped': 'Остановлены',
  },
  uk: {
    'cv.by': 'Як розкласти полотно', 'cv.pick': 'Як розкласти полотно: {by}',
    'cv.by.status': 'За статусом', 'cv.by.ws': 'За місцями', 'cv.by.own': 'Вручну',
    'cv.lane.waiting': 'Чекають на вас', 'cv.lane.working': 'Працюють', 'cv.lane.background': 'У фоні', 'cv.lane.ready': 'Готові',
    'cv.lane.failed': 'Упали', 'cv.lane.term': 'У терміналі', 'cv.lane.stopped': 'Зупинені',
  },
  es: {
    'cv.by': 'Cómo ordenar el lienzo', 'cv.pick': 'Cómo ordenar el lienzo: {by}',
    'cv.by.status': 'Por estado', 'cv.by.ws': 'Por puesto', 'cv.by.own': 'Manual',
    'cv.lane.waiting': 'Te esperan', 'cv.lane.working': 'Trabajando', 'cv.lane.background': 'En segundo plano', 'cv.lane.ready': 'Listas',
    'cv.lane.failed': 'Fallaron', 'cv.lane.term': 'En el terminal', 'cv.lane.stopped': 'Detenidas',
  },
});
