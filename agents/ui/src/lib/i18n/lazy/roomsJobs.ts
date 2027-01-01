import { defineMessages } from '../define';

// "Schedule": the words of the list and of the form, of the row in the panel and of what the clock has sent in the feed. They come with the room (rooms/say.ts).
// How a run ended (`rm.j.answered`, …) and why one did not go (`rm.j.no.<why>`) are in rooms.ts with the note of what a bot has set (`rm.n.job…`), the refusals
// (`rm.r.job_…`, `rm.r.not_…`) in i18n/messages/rooms.ts, the picker of the time (`fl.f.often`, "once", the next starts) in when.ts, the line of the section
// "Jobs" in i18n/messages/roomsJobs.ts.
export default defineMessages({
  en: {
    'rm.j.title': 'Schedule', 'rm.j.row': '{n} · {when}', 'rm.j.one': 'Scheduled message', 'rm.j.new': 'New scheduled message', 'rm.j.ofBot': 'a job of the bot {bot}',
    // The list
    'rm.j.first': 'The room can begin by itself: the message goes at the right time, as if you had written it', 'rm.j.allAnswer': 'everyone answers', 'rm.j.by': 'set by the bot {bot}', 'rm.j.once': 'once, {at}',
    'rm.j.next': 'next: {when}', 'rm.j.on': 'On', 'rm.j.off': 'off', 'rm.j.over': 'over already', 'rm.j.held': 'stands: {bot} is not in the room', 'rm.j.cost': 'Each run costs as much as one message of yours',
    'rm.j.unread': 'The schedule was not read: {why}',
    // The form
    'rm.j.what': 'What to write', 'rm.j.whatBot': 'What the bot has noted for itself', 'rm.j.who': 'Who answers', 'rm.j.lead': 'the lead ({bot})', 'rm.j.all': 'everyone', 'rm.j.when': 'When',
    'rm.j.perDay.one': '{n} time a day, about {sum}', 'rm.j.perDay.few': '{n} times a day, about {sum}', 'rm.j.perDay.many': '{n} times a day, about {sum}', 'rm.j.perDay.other': '{n} times a day, about {sum}',
    'rm.j.times.one': '{n} time a day', 'rm.j.times.few': '{n} times a day', 'rm.j.times.many': '{n} times a day', 'rm.j.times.other': '{n} times a day',
    'rm.j.budget': 'The day limit of the bot does not hold it, the limit of the room does', 'rm.j.hush': 'With nothing to tell the bot keeps silent: one grey line in the feed, no notification',
    'rm.j.run': 'Run now', 'rm.j.saveRun': 'Save and run', 'rm.j.runs': 'Past runs', 'rm.j.noRuns': 'No runs yet',
    'rm.j.asleep': 'It will not wake a stopped workspace.', 'rm.j.wakeHow': 'To wake it, this text has to become your word: the bots will carry it out as a message of yours', 'rm.j.wake': 'Let it wake',
    'rm.j.wakeOff': 'It will not wake a stopped workspace: “Wake on a message” is off',
    'rm.j.del': 'Delete “{name}” from the schedule?', 'rm.j.delLose': 'Its past runs go too',
    // The feed
    'rm.j.mark': 'by the schedule · {when}', 'rm.j.markBot': 'by the schedule · {name} · {time}', 'rm.j.foldedOnce': '{name}: nothing new · {time}',
    'rm.j.folded.one': '{name}: nothing new · {n} time, the last one at {time}', 'rm.j.folded.few': '{name}: nothing new · {n} times, the last one at {time}',
    'rm.j.folded.many': '{name}: nothing new · {n} times, the last one at {time}', 'rm.j.folded.other': '{name}: nothing new · {n} times, the last one at {time}',
    'rm.j.markHand': 'run by you · {when}', 'rm.j.markBotHand': 'run by you · {name} · {time}',
    // A schedule there are no simple words for
    'rm.j.monthly': 'on day {day} of every month at {t}', 'rm.j.span': '{every} from {a} to {b}',
    // What waits, what was not saved, what a press has come to
    'rm.j.waits': '{when} is waiting: {why}', 'rm.j.way.busy': 'the room is busy', 'rm.j.way.stands': 'the room is waiting for you', 'rm.j.way.you': 'the bot is waiting for a message from you', 'rm.j.no.you': 'the bot was waiting for a message from you',
    'rm.j.rowHeld': '{n} · standing', 'rm.j.rowWaits': '{n} · waiting', 'rm.j.past': 'Over', 'rm.j.limit': 'The room’s limit for a day: {sum}',
    'rm.j.unsaved': 'The changes are not saved', 'rm.j.unsavedNew': 'The message is not saved', 'rm.j.begun': 'there is one you have begun', 'rm.j.draft': 'Not saved. Now: {now}', 'rm.j.draftNew': 'Begun earlier and not saved',
    'rm.j.saving': 'Saving…', 'rm.j.running': 'Starting…', 'rm.j.saved': 'Saved · {when}', 'rm.j.savedOff': 'Saved, off', 'rm.j.savedBare': 'Saved', 'rm.j.savedNot': 'Saved, but not run. {why}', 'rm.j.notRun': '{name}: did not run, {why}',
    'rm.j.woken': 'Now it wakes a stopped workspace', 'rm.j.saveFirst': 'Save the changes first', 'rm.j.notOn': 'not switched on: {why}', 'rm.j.notOff': 'not switched off: {why}', 'rm.j.leftOn': '{name}: still on, {why}', 'rm.j.leftOff': '{name}: still off, {why}',
    'rm.j.lost': 'no connection', 'rm.j.lostSave': 'No connection: not saved. Try again when the network is back', 'rm.j.lostRun': 'No connection: nobody knows whether it runs. Try again', 'rm.j.lostAny': 'No connection. Try again when the network is back',
  },
  ru: {
    'rm.j.title': 'Расписание', 'rm.j.row': '{n} · {when}', 'rm.j.one': 'Сообщение по расписанию', 'rm.j.new': 'Новое сообщение по расписанию', 'rm.j.ofBot': 'задание бота {bot}',
    // The list
    'rm.j.first': 'Комната может начинать сама: сообщение уйдёт в нужное время, как будто его написали вы', 'rm.j.allAnswer': 'ответят все', 'rm.j.by': 'поставил бот {bot}', 'rm.j.once': 'один раз, {at}',
    'rm.j.next': 'следующее {when}', 'rm.j.on': 'Включено', 'rm.j.off': 'выключено', 'rm.j.over': 'уже прошло', 'rm.j.held': 'стоит: {bot} не в комнате', 'rm.j.cost': 'Каждый запуск стоит как одно ваше сообщение',
    'rm.j.unread': 'Расписание не прочитано: {why}',
    // The form
    'rm.j.what': 'Что написать', 'rm.j.whatBot': 'Что бот себе записал', 'rm.j.who': 'Кто ответит', 'rm.j.lead': 'ведущий ({bot})', 'rm.j.all': 'все', 'rm.j.when': 'Когда',
    'rm.j.perDay.one': '{n} раз в день, около {sum}', 'rm.j.perDay.few': '{n} раза в день, около {sum}', 'rm.j.perDay.many': '{n} раз в день, около {sum}', 'rm.j.perDay.other': '{n} раза в день, около {sum}',
    'rm.j.times.one': '{n} раз в день', 'rm.j.times.few': '{n} раза в день', 'rm.j.times.many': '{n} раз в день', 'rm.j.times.other': '{n} раза в день',
    'rm.j.budget': 'Дневной предел бота его не держит, держит предел комнаты', 'rm.j.hush': 'Рассказать нечего — бот промолчит: одна серая строка в ленте, без уведомления',
    'rm.j.run': 'Запустить сейчас', 'rm.j.saveRun': 'Сохранить и запустить', 'rm.j.runs': 'Прошлые запуски', 'rm.j.noRuns': 'Запусков ещё не было',
    'rm.j.asleep': 'Остановленное рабочее место не разбудит.', 'rm.j.wakeHow': 'Чтобы будило, этот текст должен стать вашим словом: боты выполнят его, как ваше сообщение', 'rm.j.wake': 'Пусть будит',
    'rm.j.wakeOff': 'Остановленное рабочее место не разбудит: «Будить по сообщению» выключено',
    'rm.j.del': 'Удалить из расписания «{name}»?', 'rm.j.delLose': 'Прошлые запуски тоже пропадут',
    // The feed
    'rm.j.mark': 'по расписанию · {when}', 'rm.j.markBot': 'по расписанию · {name} · {time}', 'rm.j.foldedOnce': '{name}: нового нет · {time}',
    'rm.j.folded.one': '{name}: нового нет · {n} раз, последний в {time}', 'rm.j.folded.few': '{name}: нового нет · {n} раза, последний в {time}',
    'rm.j.folded.many': '{name}: нового нет · {n} раз, последний в {time}', 'rm.j.folded.other': '{name}: нового нет · {n} раза, последний в {time}',
    'rm.j.markHand': 'запущено вами · {when}', 'rm.j.markBotHand': 'запущено вами · {name} · {time}',
    // A schedule there are no simple words for
    'rm.j.monthly': '{day}-го числа каждого месяца в {t}', 'rm.j.span': '{every} с {a} до {b}',
    // What waits, what was not saved, what a press has come to
    'rm.j.waits': '{when} ждёт: {why}', 'rm.j.way.busy': 'комната занята', 'rm.j.way.stands': 'комната ждёт вас', 'rm.j.way.you': 'бот ждёт вашего сообщения', 'rm.j.no.you': 'бот ждал вашего сообщения',
    'rm.j.rowHeld': '{n} · стоит', 'rm.j.rowWaits': '{n} · ждёт', 'rm.j.past': 'Прошедшие', 'rm.j.limit': 'Предел комнаты на день: {sum}',
    'rm.j.unsaved': 'Изменения не сохранены', 'rm.j.unsavedNew': 'Сообщение не сохранено', 'rm.j.begun': 'есть начатое сообщение', 'rm.j.draft': 'Не сохранено. Сейчас: {now}', 'rm.j.draftNew': 'Начато раньше и не сохранено',
    'rm.j.saving': 'Сохраняю…', 'rm.j.running': 'Запускаю…', 'rm.j.saved': 'Сохранено · {when}', 'rm.j.savedOff': 'Сохранено, выключено', 'rm.j.savedBare': 'Сохранено', 'rm.j.savedNot': 'Сохранено, но не запущено. {why}', 'rm.j.notRun': '{name}: не запущено, {why}',
    'rm.j.woken': 'Теперь будит остановленное рабочее место', 'rm.j.saveFirst': 'Сначала сохраните изменения', 'rm.j.notOn': 'не включено: {why}', 'rm.j.notOff': 'не выключено: {why}', 'rm.j.leftOn': '{name}: осталось включено, {why}', 'rm.j.leftOff': '{name}: осталось выключено, {why}',
    'rm.j.lost': 'нет связи', 'rm.j.lostSave': 'Нет связи: не сохранено. Повторите, когда сеть появится', 'rm.j.lostRun': 'Нет связи: запуск не подтверждён. Повторите', 'rm.j.lostAny': 'Нет связи. Повторите, когда сеть появится',
  },
  uk: {
    'rm.j.title': 'Розклад', 'rm.j.row': '{n} · {when}', 'rm.j.one': 'Повідомлення за розкладом', 'rm.j.new': 'Нове повідомлення за розкладом', 'rm.j.ofBot': 'завдання бота {bot}',
    // The list
    'rm.j.first': 'Кімната може починати сама: повідомлення піде в потрібний час, ніби його написали ви', 'rm.j.allAnswer': 'відповідять усі', 'rm.j.by': 'поставив бот {bot}', 'rm.j.once': 'один раз, {at}',
    'rm.j.next': 'наступне {when}', 'rm.j.on': 'Увімкнено', 'rm.j.off': 'вимкнено', 'rm.j.over': 'уже минуло', 'rm.j.held': 'стоїть: {bot} не в кімнаті', 'rm.j.cost': 'Кожен запуск коштує як одне ваше повідомлення',
    'rm.j.unread': 'Розклад не прочитано: {why}',
    // The form
    'rm.j.what': 'Що написати', 'rm.j.whatBot': 'Що бот собі записав', 'rm.j.who': 'Хто відповість', 'rm.j.lead': 'ведучий ({bot})', 'rm.j.all': 'усі', 'rm.j.when': 'Коли',
    'rm.j.perDay.one': '{n} раз на день, близько {sum}', 'rm.j.perDay.few': '{n} рази на день, близько {sum}', 'rm.j.perDay.many': '{n} разів на день, близько {sum}', 'rm.j.perDay.other': '{n} раза на день, близько {sum}',
    'rm.j.times.one': '{n} раз на день', 'rm.j.times.few': '{n} рази на день', 'rm.j.times.many': '{n} разів на день', 'rm.j.times.other': '{n} раза на день',
    'rm.j.budget': 'Денний ліміт бота його не тримає, тримає ліміт кімнати', 'rm.j.hush': 'Нема чого розповісти — бот промовчить: один сірий рядок у стрічці, без сповіщення',
    'rm.j.run': 'Запустити зараз', 'rm.j.saveRun': 'Зберегти й запустити', 'rm.j.runs': 'Минулі запуски', 'rm.j.noRuns': 'Запусків ще не було',
    'rm.j.asleep': 'Зупинене робоче місце не розбудить.', 'rm.j.wakeHow': 'Щоб будило, цей текст має стати вашим словом: боти виконають його, як ваше повідомлення', 'rm.j.wake': 'Нехай будить',
    'rm.j.wakeOff': 'Зупинене робоче місце не розбудить: «Будити за повідомленням» вимкнено',
    'rm.j.del': 'Видалити з розкладу «{name}»?', 'rm.j.delLose': 'Минулі запуски теж зникнуть',
    // The feed
    'rm.j.mark': 'за розкладом · {when}', 'rm.j.markBot': 'за розкладом · {name} · {time}', 'rm.j.foldedOnce': '{name}: нового немає · {time}',
    'rm.j.folded.one': '{name}: нового немає · {n} раз, останній о {time}', 'rm.j.folded.few': '{name}: нового немає · {n} рази, останній о {time}',
    'rm.j.folded.many': '{name}: нового немає · {n} разів, останній о {time}', 'rm.j.folded.other': '{name}: нового немає · {n} раза, останній о {time}',
    'rm.j.markHand': 'запущено вами · {when}', 'rm.j.markBotHand': 'запущено вами · {name} · {time}',
    // A schedule there are no simple words for
    'rm.j.monthly': '{day}-го числа щомісяця о {t}', 'rm.j.span': '{every} з {a} до {b}',
    // What waits, what was not saved, what a press has come to
    'rm.j.waits': '{when} чекає: {why}', 'rm.j.way.busy': 'кімната зайнята', 'rm.j.way.stands': 'кімната чекає на вас', 'rm.j.way.you': 'бот чекає вашого повідомлення', 'rm.j.no.you': 'бот чекав вашого повідомлення',
    'rm.j.rowHeld': '{n} · стоїть', 'rm.j.rowWaits': '{n} · чекає', 'rm.j.past': 'Минулі', 'rm.j.limit': 'Денний ліміт кімнати: {sum}',
    'rm.j.unsaved': 'Зміни не збережено', 'rm.j.unsavedNew': 'Повідомлення не збережено', 'rm.j.begun': 'є розпочате повідомлення', 'rm.j.draft': 'Не збережено. Зараз: {now}', 'rm.j.draftNew': 'Розпочато раніше й не збережено',
    'rm.j.saving': 'Зберігаю…', 'rm.j.running': 'Запускаю…', 'rm.j.saved': 'Збережено · {when}', 'rm.j.savedOff': 'Збережено, вимкнено', 'rm.j.savedBare': 'Збережено', 'rm.j.savedNot': 'Збережено, але не запущено. {why}', 'rm.j.notRun': '{name}: не запущено, {why}',
    'rm.j.woken': 'Тепер будить зупинене робоче місце', 'rm.j.saveFirst': 'Спершу збережіть зміни', 'rm.j.notOn': 'не ввімкнено: {why}', 'rm.j.notOff': 'не вимкнено: {why}', 'rm.j.leftOn': '{name}: лишилося ввімкненим, {why}', 'rm.j.leftOff': '{name}: лишилося вимкненим, {why}',
    'rm.j.lost': 'немає зв’язку', 'rm.j.lostSave': 'Немає зв’язку: не збережено. Повторіть, коли мережа з’явиться', 'rm.j.lostRun': 'Немає зв’язку: запуск не підтверджено. Повторіть', 'rm.j.lostAny': 'Немає зв’язку. Повторіть, коли мережа з’явиться',
  },
  es: {
    'rm.j.title': 'Horario', 'rm.j.row': '{n} · {when}', 'rm.j.one': 'Mensaje programado', 'rm.j.new': 'Nuevo mensaje programado', 'rm.j.ofBot': 'encargo del bot {bot}',
    // The list
    'rm.j.first': 'La sala puede empezar sola: el mensaje sale a su hora, como si lo hubieras escrito tú', 'rm.j.allAnswer': 'responden todos', 'rm.j.by': 'lo puso el bot {bot}', 'rm.j.once': 'una vez, {at}',
    'rm.j.next': 'próximo: {when}', 'rm.j.on': 'Encendido', 'rm.j.off': 'apagado', 'rm.j.over': 'ya pasó', 'rm.j.held': 'parado: {bot} no está en la sala', 'rm.j.cost': 'Cada ejecución cuesta lo que un mensaje tuyo',
    'rm.j.unread': 'No se leyó el horario: {why}',
    // The form
    'rm.j.what': 'Qué escribir', 'rm.j.whatBot': 'Lo que el bot se apuntó', 'rm.j.who': 'Quién responde', 'rm.j.lead': 'el líder ({bot})', 'rm.j.all': 'todos', 'rm.j.when': 'Cuándo',
    'rm.j.perDay.one': '{n} vez al día, unos {sum}', 'rm.j.perDay.few': '{n} veces al día, unos {sum}', 'rm.j.perDay.many': '{n} veces al día, unos {sum}', 'rm.j.perDay.other': '{n} veces al día, unos {sum}',
    'rm.j.times.one': '{n} vez al día', 'rm.j.times.few': '{n} veces al día', 'rm.j.times.many': '{n} veces al día', 'rm.j.times.other': '{n} veces al día',
    'rm.j.budget': 'No lo frena el límite del día del bot, lo frena el de la sala', 'rm.j.hush': 'Si no hay nada que contar, el bot calla: una línea gris en la sala, sin notificación',
    'rm.j.run': 'Ejecutar ahora', 'rm.j.saveRun': 'Guardar y ejecutar', 'rm.j.runs': 'Ejecuciones anteriores', 'rm.j.noRuns': 'Aún no hubo ejecuciones',
    'rm.j.asleep': 'No despertará un puesto de trabajo detenido.', 'rm.j.wakeHow': 'Para que lo despierte, este texto tiene que ser palabra tuya: los bots lo cumplirán como un mensaje tuyo', 'rm.j.wake': 'Que lo despierte',
    'rm.j.wakeOff': 'No despertará un puesto de trabajo detenido: «Despertar con un mensaje» está apagado',
    'rm.j.del': '¿Borrar del horario «{name}»?', 'rm.j.delLose': 'Las ejecuciones anteriores también se pierden',
    // The feed
    'rm.j.mark': 'por horario · {when}', 'rm.j.markBot': 'por horario · {name} · {time}', 'rm.j.foldedOnce': '{name}: nada nuevo · {time}',
    'rm.j.folded.one': '{name}: nada nuevo · {n} vez, la última a las {time}', 'rm.j.folded.few': '{name}: nada nuevo · {n} veces, la última a las {time}',
    'rm.j.folded.many': '{name}: nada nuevo · {n} veces, la última a las {time}', 'rm.j.folded.other': '{name}: nada nuevo · {n} veces, la última a las {time}',
    'rm.j.markHand': 'lanzado por ti · {when}', 'rm.j.markBotHand': 'lanzado por ti · {name} · {time}',
    // A schedule there are no simple words for
    'rm.j.monthly': 'el día {day} de cada mes a las {t}', 'rm.j.span': '{every} de {a} a {b}',
    // What waits, what was not saved, what a press has come to
    'rm.j.waits': '{when} espera: {why}', 'rm.j.way.busy': 'la sala está ocupada', 'rm.j.way.stands': 'la sala te espera', 'rm.j.way.you': 'el bot espera un mensaje tuyo', 'rm.j.no.you': 'el bot esperaba un mensaje tuyo',
    'rm.j.rowHeld': '{n} · parado', 'rm.j.rowWaits': '{n} · en espera', 'rm.j.past': 'Ya pasaron', 'rm.j.limit': 'Límite de la sala para un día: {sum}',
    'rm.j.unsaved': 'Los cambios no se guardaron', 'rm.j.unsavedNew': 'El mensaje no se guardó', 'rm.j.begun': 'hay uno empezado', 'rm.j.draft': 'Sin guardar. Ahora: {now}', 'rm.j.draftNew': 'Empezado antes y sin guardar',
    'rm.j.saving': 'Guardando…', 'rm.j.running': 'Ejecutando…', 'rm.j.saved': 'Guardado · {when}', 'rm.j.savedOff': 'Guardado, apagado', 'rm.j.savedBare': 'Guardado', 'rm.j.savedNot': 'Guardado, pero no ejecutado. {why}', 'rm.j.notRun': '{name}: no se ejecutó, {why}',
    'rm.j.woken': 'Ahora despierta un puesto de trabajo detenido', 'rm.j.saveFirst': 'Primero guarda los cambios', 'rm.j.notOn': 'no se encendió: {why}', 'rm.j.notOff': 'no se apagó: {why}', 'rm.j.leftOn': '{name}: sigue encendido, {why}', 'rm.j.leftOff': '{name}: sigue apagado, {why}',
    'rm.j.lost': 'sin conexión', 'rm.j.lostSave': 'Sin conexión: no se guardó. Repite cuando vuelva la red', 'rm.j.lostRun': 'Sin conexión: no se sabe si se ejecuta. Repite', 'rm.j.lostAny': 'Sin conexión. Repite cuando vuelva la red',
  },
});
