import { defineMessages } from '../define';

// A bot's requests: the host's limits as its ledger counts them now, in words over the rows of "The bot’s requests" — sentences of counters, a counter near its
// limit with the words "nearly used up", at it "used up"; all the conversations open next to the main chat with the owner's ("chats open in all N of 8",
// `thread_open.threads`) (the numbers are the host's); and where a call sent went — into the app open then, by push, to a channel ("sent: to the app, by push"); a
// refusal `no_route` of such a service — nobody to deliver it to (not a word of what was open: a row does not say which service decided it). A request to open a
// conversation decided, its conversation not opened yet — "opening".
export default defineMessages({
  en: {
    'rq.lm.day': 'In the last day:', 'rq.lm.notify': 'notifications {used} of {max}', 'rq.lm.ws': 'the workspace’s {used} of {max}', 'rq.lm.opened': 'chats opened {used} of {max}',
    'rq.lm.open': 'Chats the bot opened, open now: {used} of {max}', 'rq.lm.hour': 'In the last hour: the workspace’s requests {used} of {max}', 'rq.lm.full': 'used up', 'rq.lm.near': 'nearly used up', 'rq.lm.threads': 'chats open in all {used} of {max}',
    'rq.via.app': 'to the app', 'rq.via.push': 'by push', 'rq.via.channel': 'to a channel',
    'rq.why.no_routeAny': 'nobody to deliver it to',
    'rq.st.opening': 'opening, waiting for the host',
  },
  ru: {
    'rq.lm.day': 'За последние сутки:', 'rq.lm.notify': 'уведомлений {used} из {max}', 'rq.lm.ws': 'у рабочего места {used} из {max}', 'rq.lm.opened': 'открыто чатов {used} из {max}',
    'rq.lm.open': 'Открытых ботом чатов сейчас {used} из {max}', 'rq.lm.hour': 'За последний час просьб рабочего места {used} из {max}', 'rq.lm.full': 'исчерпан', 'rq.lm.near': 'почти исчерпан', 'rq.lm.threads': 'открыто чатов всего {used} из {max}',
    'rq.via.app': 'в приложение', 'rq.via.push': 'пушем', 'rq.via.channel': 'в канал',
    'rq.why.no_routeAny': 'некому доставить',
    'rq.st.opening': 'открывается, ждёт ответа хоста',
  },
  uk: {
    'rq.lm.day': 'За останню добу:', 'rq.lm.notify': 'сповіщень {used} з {max}', 'rq.lm.ws': 'у робочого місця {used} з {max}', 'rq.lm.opened': 'відкрито чатів {used} з {max}',
    'rq.lm.open': 'Відкритих ботом чатів зараз {used} з {max}', 'rq.lm.hour': 'За останню годину прохань робочого місця {used} з {max}', 'rq.lm.full': 'вичерпано', 'rq.lm.near': 'майже вичерпано', 'rq.lm.threads': 'відкрито чатів усього {used} з {max}',
    'rq.via.app': 'у застосунок', 'rq.via.push': 'пушем', 'rq.via.channel': 'у канал',
    'rq.why.no_routeAny': 'нікому доставити',
    'rq.st.opening': 'відкривається, чекає відповіді хоста',
  },
  es: {
    'rq.lm.day': 'En el último día:', 'rq.lm.notify': 'avisos {used} de {max}', 'rq.lm.ws': 'del espacio de trabajo {used} de {max}', 'rq.lm.opened': 'chats abiertos {used} de {max}',
    'rq.lm.open': 'Chats abiertos por el bot ahora: {used} de {max}', 'rq.lm.hour': 'En la última hora: peticiones del espacio de trabajo {used} de {max}', 'rq.lm.full': 'agotado', 'rq.lm.near': 'casi agotado', 'rq.lm.threads': 'chats abiertos en total {used} de {max}',
    'rq.via.app': 'a la aplicación', 'rq.via.push': 'por push', 'rq.via.channel': 'a un canal',
    'rq.why.no_routeAny': 'no había a quién entregarlo',
    'rq.st.opening': 'abriéndose, espera la respuesta del host',
  },
});
