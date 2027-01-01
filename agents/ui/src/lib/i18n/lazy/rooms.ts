import { defineMessages } from '../define';

// The rooms of the bots: the words of an open room and of the form of a new one. They come with it: rooms/part.ts adds them to the dictionaries before anything is
// drawn. What the list, "Inbox" and a refusal need too is in i18n/messages/rooms.ts. A code of the service is a part of its key: `rm.n.no.<why>` a turn without an
// answer, `rm.n.waits.…` one that the others do not wait for any more, `rm.w.<state or why>` a line at work. The names of the bots stand in the nominative, no
// word near them has a gender. Here are the words of its codes and what all its parts say; those of a part alone stand in a list of its own — roomsEdit.ts "Room",
// roomsJobs.ts "Schedule", roomsFiles.ts "Files".
export default defineMessages({
  en: {
    // The feed
    'rm.lead': 'lead', 'rm.members': 'Members', 'rm.trace': 'What the bot read and did', 'rm.toAll': 'to everyone', 'rm.late': 'a late answer', 'rm.more': '{n} more',
    'rm.cut': 'This is the beginning. The whole of it is in the bot’s chat', 'rm.sum': '{sum} for this request', 'rm.sumMore': '{sum} or more for this request: not every model has a known price',
    'rm.sumNone': 'the price of this request is not known', 'rm.you': 'you', 'rm.picture': 'Picture {n}',
    'rm.sumTip': 'Your message and all that the bots and their workers did because of it. With a subscription nothing is charged: this is what it would cost by the price list',
    // Notes
    'rm.n.quiet': '{bot}: nothing to add', 'rm.n.stopped': '{bot}: stopped by you', 'rm.n.stoppedAll': 'You stopped the room', 'rm.n.workspace': 'The workspace stopped in the middle of the work',
    'rm.n.gone': '{bot}: the bot was deleted, the answers stay', 'rm.n.waits.owner': '{bot} is waiting for you. The others went on, the answer will come later',
    'rm.n.waits.limit': '{bot}: the limit of the sign-in. The others went on, the answer will come later',
    'rm.n.waits.limitAt': '{bot}: the limit of the sign-in until {at}. The others went on, the answer will come later',
    'rm.n.waits.limitAtDay': '{bot}: the limit of the sign-in until {time}, {date}. The others went on, the answer will come later',
    'rm.n.waits.chat': '{bot}: answering in another chat. The others went on, the answer will come later', 'rm.n.waits.you': '{bot} is waiting for a message from you. The others went on',
    'rm.n.waits.other': '{bot} does not answer yet. The others went on', 'rm.n.no.error': '{bot}: no answer, the engine reported an error: {words}', 'rm.n.no.engine': '{bot}: the engine does not start. {words}',
    'rm.n.no.paused': '{bot}: paused, does not answer another bot', 'rm.n.no.budget': '{bot}: the day limit of this bot is used up', 'rm.n.no.spending': '{bot}: the day limit of spending is used up',
    'rm.n.no.adapter': '{bot}: the workspace does not know rooms. Update it in “Workspaces”', 'rm.n.no.empty': '{bot}: an empty answer', 'rm.n.no.unknown': '{bot}: the answer was lost in a restart. Ask again',
    'rm.n.no.closed': '{bot}: the bot’s chat was deleted. A new one begins with the next message', 'rm.n.no.expired': '{bot}: the workspace did not take the message within a day',
    'rm.n.no.other': '{bot}: no answer. {words}',
    'rm.n.money': '{bot}: stopped, the room’s money for today is used up', 'rm.n.no.provider': '{bot}: no answer, the provider of the model does not respond',
    'rm.n.no.providerLimit': '{bot}: no answer, the provider’s limit is used up', 'rm.again': 'Ask again',
    // …(`rm.n.<code>`): who is here, the instructions, a new beginning — a divider —, what a bot has set
    'rm.n.joined': '{bot} is in the room now', 'rm.n.out': '{bot} is no longer in the room', 'rm.n.outLead': '{bot} is no longer in the room. {lead} leads', 'rm.n.about': 'The instructions for all were changed',
    'rm.n.aboutOff': 'The instructions for all were taken away', 'rm.n.anew': 'begun anew · {time}', 'rm.n.anewUnder': 'The bots do not remember what is above',
    'rm.n.job': '{bot} puts into the schedule: “{name}”, {when}', 'rm.n.jobAsleep': 'It will not wake a stopped workspace', 'rm.n.jobWake': 'Let it wake…',
    // A worker of a bot asks the owner
    'rm.wLeave': '{bot}: a worker asks for permission', 'rm.wAsks': '{bot}: a worker is asking', 'rm.wPlan': '{bot}: a worker’s plan waits for your decision',
    // Who is at work
    'rm.w.thinks': '{bot} is thinking · {time}', 'rm.w.begins': '{bot} is thinking', 'rm.w.line': '{bot} is waiting: two think at a time', 'rm.w.lineOne': '{bot} is waiting: the second one thinks in another room', 'rm.w.lineTwo': '{bot} is waiting: two think in other rooms', 'rm.w.start': '{bot} is waiting: the workspace is starting',
    'rm.w.stopped': '{bot} is waiting: the workspace is stopped', 'rm.w.owner': '{bot} is waiting for you', 'rm.w.limit': '{bot}: the limit of the sign-in',
    'rm.w.limitAt': '{bot}: the limit of the sign-in until {at}', 'rm.w.limitAtDay': '{bot}: the limit of the sign-in until {time}, {date}', 'rm.w.chat': '{bot}: answering in another chat',
    'rm.w.busy': '{bot}: still at the request before', 'rm.w.pause': '{bot}: paused, waiting for a message from you', 'rm.w.stood': '{bot}: the limit of the sign-in holds, waiting for a message from you',
    'rm.w.budget': '{bot}: the budget of the chat is used up, waiting for a message from you', 'rm.w.spending': '{bot}: the limit of spending', 'rm.w.settings': '{bot}: the settings are being updated',
    'rm.w.engine': '{bot}: the engine does not start yet', 'rm.w.silent': '{bot} is waiting: the workspace does not answer', 'rm.w.apart': '{bot}: a worker is at work', 'rm.w.apartYou': '{bot}: a worker is waiting for you',
    'rm.w.stopping': '{bot}: stopping', 'rm.w.files': '{bot}: files are being copied', 'rm.w.money': '{bot} will answer tomorrow: the room’s money for today is used up', 'rm.w.other': '{bot} is waiting', 'rm.w.many': '{a} thinking, {b} waiting', 'rm.w.manyThink': '{a} thinking', 'rm.w.manyWait': '{b} waiting',
    'rm.now': 'Who is at work', 'rm.stopOne': 'Stop {bot}', 'rm.stopAll': 'Stop everyone',
    // Who answers
    'rm.picks': 'Ask a bot by name', 'rm.a.label': 'Everyone answers', 'rm.a.one': '{bot} answers', 'rm.a.only': 'only {bot} answers', 'rm.a.two': '{a} and {b} answer', 'rm.a.onlyTwo': 'only {a} and {b} answer',
    'rm.a.n.one': '{n} bot answers', 'rm.a.n.few': '{n} bots answer', 'rm.a.n.many': '{n} bots answer', 'rm.a.n.other': '{n} bots answer',
    'rm.a.cost2': 'about twice the price of one answer', 'rm.a.cost3': 'about three times the price of one answer', 'rm.a.cost4': 'about four times the price of one answer',
    'rm.a.cost5': 'about five times the price of one answer', 'rm.a.cost6': 'about six times the price of one answer',
    'rm.a.short2': 'twice the price', 'rm.a.short3': 'three times the price', 'rm.a.short4': 'four times the price', 'rm.a.short5': 'five times the price', 'rm.a.short6': 'six times the price', 'rm.a.nobody': 'no such bot here, {who}',
    // The field, what is not sent yet
    'rm.c.every': 'all', 'rm.c.pictures': 'Only pictures can be sent to a room', 'rm.c.many': '{max} pictures at most: take some out', 'rm.c.big': 'The pictures are too large together: send some of them apart', 'rm.c.nothing': 'Write what to ask',
    'rm.u.sending': 'sending', 'rm.u.offline': 'waiting for the network', 'rm.u.refused': 'not sent: {why}', 'rm.u.again': 'Try again', 'rm.u.drop': 'Remove',
    // The members
    'rm.m.thinks': 'thinking', 'rm.m.you': 'waiting for you', 'rm.m.waits': 'waiting', 'rm.m.quiet': 'quiet', 'rm.m.ask': 'Ask', 'rm.m.askBot': 'Ask {bot}', 'rm.m.lead': 'Make the lead', 'rm.m.open': 'Open the bot',
    'rm.m.today': 'Today', 'rm.m.unpriced': 'or more: not every model has a known price', 'rm.m.limit': 'Day limit', 'rm.m.none': 'none', 'rm.m.added': '{limit} + {added} for today', 'rm.m.noLimit': 'No limit',
    'rm.m.range': 'From 0 to {max}, two places after the point at most', 'rm.m.delete': 'Delete the room', 'rm.m.deleted': 'The room is deleted',
    'rm.m.deleteAsk': 'Delete the room “{room}”? Its messages and the bots’ chats in it cannot be brought back. What was done in files stays', 'rm.m.deleteBusy': 'Work that will be cut off now: {who}', 'rm.m.worker': 'the worker “{task}”',
    // How a run of the schedule ended (`rm.j.<status>`), why one did not go (`rm.j.no.<why>`)
    'rm.j.going': 'under way', 'rm.j.answered': 'an answer', 'rm.j.quiet': 'nothing new', 'rm.j.failed': 'no answer', 'rm.j.stands': 'the room is waiting for you', 'rm.j.stopped': 'stopped by you', 'rm.j.skipped': 'skipped: {why}',
    'rm.j.no.busy': 'the room was busy', 'rm.j.no.stands': 'the room was waiting for you', 'rm.j.no.money': 'the money for the day was used up', 'rm.j.no.workspace': 'the workspace is stopped', 'rm.j.no.paused': 'the bot is paused',
    'rm.j.no.spending': 'the day limit of spending', 'rm.j.no.off': 'the bot may not set itself jobs', 'rm.j.no.budget': 'the day limit of the bot', 'rm.j.no.day_limit': '48 runs in a day', 'rm.j.no.out': 'the bot was not in the room',
    'rm.j.no.missed': 'the server was off', 'rm.j.no.expired': 'did not go within 7 days',
    // "Delete the room?" with the schedule and the files in it, each named once its part is there
    'rm.q.del': 'Delete the room “{room}”?', 'rm.q.delJobs': 'The messages, the bots’ chats and the whole schedule cannot be brought back.',
    'rm.q.delFiles': 'The messages, the bots’ chats and the files that were sent cannot be brought back, nor the folder agentverse-files of this room, even if a bot has edited something in it.',
    'rm.q.delAll': 'The messages, the bots’ chats, the whole schedule and the files that were sent cannot be brought back, nor the folder agentverse-files of this room, even if a bot has edited something in it.',
    'rm.q.delKeep': 'What was done in files stays.', 'rm.q.delRest': 'Everything else that was done in files stays.', 'rm.q.delYes': 'Delete',
    // A new room
    'rm.f.title': 'New room', 'rm.f.ws': 'Workspace', 'rm.f.name': 'Name', 'rm.f.who': 'Who is in the room, 2 to 6', 'rm.f.create': 'Create', 'rm.f.making': 'Creating…', 'rm.f.few': 'at least two bots are needed',
    'rm.f.full': '{max} rooms here already', 'rm.f.old': 'update the workspace first', 'rm.f.six': 'no more than six in a room', 'rm.f.needWs': 'Choose a workspace', 'rm.f.needName': 'Name the room', 'rm.f.needBots': 'Check at least two bots',
    'rm.f.leads': 'Lead: {bot}', 'rm.f.lead': 'The lead answers when you write without a name, and calls the others itself',
    // An empty room, what cannot be read
    'rm.e.title': 'Write the first message', 'rm.e.cost': 'The first answer of each bot costs more: a new chat begins for it',
    'rm.e.how': '{lead} answers and calls whoever is needed. Ask one bot by name: @{bot}. Ask all with “@{every}” or the switch below',
    'rm.x.load': 'The room did not open: {why}', 'rm.x.old': 'This is what was read before: {why}', 'rm.x.stopped': 'The workspace is stopped', 'rm.x.starting': 'The workspace is starting…', 'rm.x.wake': 'A message wakes it',
    'rm.x.wsGone': 'The workspace {workspace} is gone. The room can be read or deleted', 'rm.x.empty': 'All bots of this room were deleted. It can be read or deleted',
    'rm.t.stopped': 'The workspace is stopped: this can be read when it runs', 'rm.t.gone': 'This chat of the bot was deleted',
  },
  ru: {
    // The feed
    'rm.lead': 'ведущий', 'rm.members': 'Участники', 'rm.trace': 'Что бот читал и делал', 'rm.toAll': 'всем', 'rm.late': 'поздний ответ', 'rm.more': 'ещё {n}',
    'rm.cut': 'Показано начало. Целиком — в чате бота', 'rm.sum': 'за этот запрос {sum}', 'rm.sumMore': 'за этот запрос {sum} и больше: цена не всех моделей известна',
    'rm.sumNone': 'цена этого запроса неизвестна', 'rm.you': 'вы', 'rm.picture': 'Картинка {n}',
    'rm.sumTip': 'Ваше сообщение и всё, что боты и их исполнители сделали из-за него. На подписке деньги не списываются: столько это стоило бы по прайсу',
    // Notes
    'rm.n.quiet': '{bot}: нечего добавить', 'rm.n.stopped': '{bot}: остановлено вами', 'rm.n.stoppedAll': 'Вы остановили комнату', 'rm.n.workspace': 'Рабочее место остановилось посреди работы',
    'rm.n.gone': '{bot}: бота удалили, ответы остались', 'rm.n.waits.owner': '{bot} ждёт вас. Остальные пошли дальше, ответ придёт позже',
    'rm.n.waits.limit': '{bot}: лимит входа. Остальные пошли дальше, ответ придёт позже',
    'rm.n.waits.limitAt': '{bot}: лимит входа до {at}. Остальные пошли дальше, ответ придёт позже',
    'rm.n.waits.limitAtDay': '{bot}: лимит входа до {time}, {date}. Остальные пошли дальше, ответ придёт позже',
    'rm.n.waits.chat': '{bot}: идёт ответ в другом чате. Остальные пошли дальше, ответ придёт позже', 'rm.n.waits.you': '{bot} ждёт вашего сообщения. Остальные пошли дальше',
    'rm.n.waits.other': '{bot} пока не отвечает. Остальные пошли дальше', 'rm.n.no.error': '{bot}: нет ответа, движок сообщил об ошибке: {words}', 'rm.n.no.engine': '{bot}: движок не запускается. {words}',
    'rm.n.no.paused': '{bot}: на паузе, на просьбу другого бота не отвечает', 'rm.n.no.budget': '{bot}: дневной предел этого бота исчерпан', 'rm.n.no.spending': '{bot}: дневной предел расходов исчерпан',
    'rm.n.no.adapter': '{bot}: рабочее место не знает комнат. Обновите его в «Рабочих местах»', 'rm.n.no.empty': '{bot}: ответ пуст', 'rm.n.no.unknown': '{bot}: ответ потерялся при перезапуске. Спросите ещё раз',
    'rm.n.no.closed': '{bot}: чат бота удалён. Со следующим сообщением начнётся новый', 'rm.n.no.expired': '{bot}: рабочее место не взяло сообщение за сутки',
    'rm.n.no.other': '{bot}: нет ответа. {words}',
    'rm.n.money': '{bot}: остановлено, деньги комнаты на сегодня кончились', 'rm.n.no.provider': '{bot}: нет ответа, поставщик модели не отвечает',
    'rm.n.no.providerLimit': '{bot}: нет ответа, лимит поставщика исчерпан', 'rm.again': 'Спросить ещё раз',
    // …(`rm.n.<code>`): who is here, the instructions, a new beginning — a divider —, what a bot has set
    'rm.n.joined': '{bot} теперь в комнате', 'rm.n.out': '{bot} больше не в комнате', 'rm.n.outLead': '{bot} больше не в комнате. Ведёт {lead}', 'rm.n.about': 'Указания всем изменены',
    'rm.n.aboutOff': 'Указания всем убраны', 'rm.n.anew': 'начато заново · {time}', 'rm.n.anewUnder': 'Того, что выше, боты не помнят',
    'rm.n.job': '{bot} ставит в расписание: «{name}», {when}', 'rm.n.jobAsleep': 'Остановленное рабочее место не разбудит', 'rm.n.jobWake': 'Пусть будит…',
    // A worker of a bot asks the owner
    'rm.wLeave': '{bot}: исполнитель просит разрешения', 'rm.wAsks': '{bot}: исполнитель спрашивает', 'rm.wPlan': '{bot}: план исполнителя ждёт решения',
    // Who is at work
    'rm.w.thinks': '{bot} думает · {time}', 'rm.w.begins': '{bot} думает', 'rm.w.line': '{bot} ждёт: сразу думают двое', 'rm.w.lineOne': '{bot} ждёт: второй думает в другой комнате', 'rm.w.lineTwo': '{bot} ждёт: двое думают в других комнатах', 'rm.w.start': '{bot} ждёт: рабочее место запускается',
    'rm.w.stopped': '{bot} ждёт: рабочее место остановлено', 'rm.w.owner': '{bot} ждёт вас', 'rm.w.limit': '{bot}: лимит входа',
    'rm.w.limitAt': '{bot}: лимит входа до {at}', 'rm.w.limitAtDay': '{bot}: лимит входа до {time}, {date}', 'rm.w.chat': '{bot}: идёт ответ в другом чате',
    'rm.w.busy': '{bot}: ещё идёт прежняя просьба', 'rm.w.pause': '{bot}: на паузе, ждёт вашего сообщения', 'rm.w.stood': '{bot}: лимит входа держится, ждёт вашего сообщения',
    'rm.w.budget': '{bot}: бюджет чата исчерпан, ждёт вашего сообщения', 'rm.w.spending': '{bot}: предел расходов', 'rm.w.settings': '{bot}: обновляются настройки',
    'rm.w.engine': '{bot}: движок пока не запускается', 'rm.w.silent': '{bot} ждёт: рабочее место не отвечает', 'rm.w.apart': '{bot}: исполнитель работает', 'rm.w.apartYou': '{bot}: исполнитель ждёт вас',
    'rm.w.stopping': '{bot}: останавливается', 'rm.w.files': '{bot}: копируются файлы', 'rm.w.money': '{bot} ответит завтра: деньги комнаты на сегодня кончились', 'rm.w.other': '{bot} ждёт', 'rm.w.many': 'думают {a}, ждут {b}', 'rm.w.manyThink': 'думают {a}', 'rm.w.manyWait': 'ждут {b}',
    'rm.now': 'Кто сейчас за работой', 'rm.stopOne': 'Остановить: {bot}', 'rm.stopAll': 'Остановить всех',
    // Who answers
    'rm.picks': 'Обратиться к боту', 'rm.a.label': 'Отвечают все', 'rm.a.one': 'ответит {bot}', 'rm.a.only': 'ответит только {bot}', 'rm.a.two': 'ответят {a} и {b}', 'rm.a.onlyTwo': 'ответят только {a} и {b}',
    'rm.a.n.one': 'ответит {n} бот', 'rm.a.n.few': 'ответят {n} бота', 'rm.a.n.many': 'ответят {n} ботов', 'rm.a.n.other': 'ответят {n} бота',
    'rm.a.cost2': 'примерно вдвое дороже одного ответа', 'rm.a.cost3': 'примерно втрое дороже одного ответа', 'rm.a.cost4': 'примерно вчетверо дороже одного ответа',
    'rm.a.cost5': 'примерно впятеро дороже одного ответа', 'rm.a.cost6': 'примерно вшестеро дороже одного ответа',
    'rm.a.short2': 'вдвое дороже', 'rm.a.short3': 'втрое дороже', 'rm.a.short4': 'вчетверо дороже', 'rm.a.short5': 'впятеро дороже', 'rm.a.short6': 'вшестеро дороже', 'rm.a.nobody': 'такого бота здесь нет, {who}',
    // The field, what is not sent yet
    'rm.c.every': 'все', 'rm.c.pictures': 'В комнату можно послать только картинки', 'rm.c.many': 'Не больше {max} картинок: уберите лишние', 'rm.c.big': 'Картинки вместе слишком большие: пошлите часть отдельно', 'rm.c.nothing': 'Напишите, что спросить',
    'rm.u.sending': 'отправляется', 'rm.u.offline': 'ждёт сети', 'rm.u.refused': 'не отправлено: {why}', 'rm.u.again': 'Повторить', 'rm.u.drop': 'Убрать',
    // The members
    'rm.m.thinks': 'думает', 'rm.m.you': 'ждёт вас', 'rm.m.waits': 'ждёт', 'rm.m.quiet': 'молчит', 'rm.m.ask': 'Спросить', 'rm.m.askBot': 'Спросить: {bot}', 'rm.m.lead': 'Сделать ведущим', 'rm.m.open': 'Открыть бота',
    'rm.m.today': 'Сегодня', 'rm.m.unpriced': 'и больше: цена не всех моделей известна', 'rm.m.limit': 'Предел на день', 'rm.m.none': 'нет', 'rm.m.added': '{limit} + {added} на сегодня', 'rm.m.noLimit': 'Без предела',
    'rm.m.range': 'От 0 до {max}, не больше двух знаков после запятой', 'rm.m.delete': 'Удалить комнату', 'rm.m.deleted': 'Комната удалена',
    'rm.m.deleteAsk': 'Удалить комнату «{room}»? Сообщения и чаты ботов в ней не вернуть. Сделанное в файлах останется', 'rm.m.deleteBusy': 'Сейчас прервётся работа: {who}', 'rm.m.worker': 'исполнитель «{task}»',
    // How a run of the schedule ended (`rm.j.<status>`), why one did not go (`rm.j.no.<why>`)
    'rm.j.going': 'идёт', 'rm.j.answered': 'ответ', 'rm.j.quiet': 'нового нет', 'rm.j.failed': 'нет ответа', 'rm.j.stands': 'комната ждёт вас', 'rm.j.stopped': 'остановлено вами', 'rm.j.skipped': 'пропущено: {why}',
    'rm.j.no.busy': 'комната была занята', 'rm.j.no.stands': 'комната ждала вас', 'rm.j.no.money': 'деньги на день кончились', 'rm.j.no.workspace': 'рабочее место остановлено', 'rm.j.no.paused': 'бот на паузе',
    'rm.j.no.spending': 'дневной предел расходов', 'rm.j.no.off': 'боту нельзя ставить себе задания', 'rm.j.no.budget': 'дневной предел бота', 'rm.j.no.day_limit': '48 запусков за сутки', 'rm.j.no.out': 'бота не было в комнате',
    'rm.j.no.missed': 'сервер был выключен', 'rm.j.no.expired': 'не вышло за 7 дней',
    // "Delete the room?" with the schedule and the files in it, each named once its part is there
    'rm.q.del': 'Удалить комнату «{room}»?', 'rm.q.delJobs': 'Сообщения, чаты ботов и всё расписание не вернуть.',
    'rm.q.delFiles': 'Сообщения, чаты ботов и присланные файлы не вернуть, вместе с папкой agentverse-files этой комнаты, даже если бот в ней что-то правил.',
    'rm.q.delAll': 'Сообщения, чаты ботов, всё расписание и присланные файлы не вернуть, вместе с папкой agentverse-files этой комнаты, даже если бот в ней что-то правил.',
    'rm.q.delKeep': 'Сделанное в файлах останется.', 'rm.q.delRest': 'Остальное, сделанное в файлах, останется.', 'rm.q.delYes': 'Удалить',
    // A new room
    'rm.f.title': 'Новая комната', 'rm.f.ws': 'Рабочее место', 'rm.f.name': 'Название', 'rm.f.who': 'Кто в комнате, от 2 до 6', 'rm.f.create': 'Создать', 'rm.f.making': 'Создаём…', 'rm.f.few': 'нужны хотя бы два бота',
    'rm.f.full': 'здесь уже {max} комнат', 'rm.f.old': 'сначала обновите рабочее место', 'rm.f.six': 'в комнате не больше шести', 'rm.f.needWs': 'Выберите рабочее место', 'rm.f.needName': 'Назовите комнату', 'rm.f.needBots': 'Отметьте хотя бы двух ботов',
    'rm.f.leads': 'Ведущий: {bot}', 'rm.f.lead': 'Ведущий отвечает, когда вы пишете без имени, и сам зовёт остальных',
    // An empty room, what cannot be read
    'rm.e.title': 'Напишите первое сообщение', 'rm.e.cost': 'Первый ответ каждого бота дороже: у него начинается новый чат',
    'rm.e.how': 'Ответит {lead} и сам позовёт, кого нужно. Одного бота спросите по имени: @{bot}. Всех — «@{every}» или переключатель внизу',
    'rm.x.load': 'Комната не открылась: {why}', 'rm.x.old': 'Показано то, что прочитано раньше: {why}', 'rm.x.stopped': 'Рабочее место остановлено', 'rm.x.starting': 'Рабочее место запускается…', 'rm.x.wake': 'Сообщение его разбудит',
    'rm.x.wsGone': 'Рабочего места {workspace} больше нет. Комнату можно прочитать или удалить', 'rm.x.empty': 'Всех ботов этой комнаты удалили. Её можно прочитать или удалить',
    'rm.t.stopped': 'Рабочее место остановлено: прочитать можно, когда оно запущено', 'rm.t.gone': 'Этот чат бота удалён',
  },
  uk: {
    // The feed
    'rm.lead': 'ведучий', 'rm.members': 'Учасники', 'rm.trace': 'Що бот читав і робив', 'rm.toAll': 'усім', 'rm.late': 'пізня відповідь', 'rm.more': 'ще {n}',
    'rm.cut': 'Показано початок. Цілком — у чаті бота', 'rm.sum': 'за цей запит {sum}', 'rm.sumMore': 'за цей запит {sum} і більше: ціна не всіх моделей відома',
    'rm.sumNone': 'ціна цього запиту невідома', 'rm.you': 'ви', 'rm.picture': 'Зображення {n}',
    'rm.sumTip': 'Ваше повідомлення і все, що боти та їхні виконавці зробили через нього. На підписці гроші не списуються: стільки це коштувало б за прайсом',
    // Notes
    'rm.n.quiet': '{bot}: нема чого додати', 'rm.n.stopped': '{bot}: зупинено вами', 'rm.n.stoppedAll': 'Ви зупинили кімнату', 'rm.n.workspace': 'Робоче місце зупинилося посеред роботи',
    'rm.n.gone': '{bot}: бота видалили, відповіді лишилися', 'rm.n.waits.owner': '{bot} чекає на вас. Інші пішли далі, відповідь надійде пізніше',
    'rm.n.waits.limit': '{bot}: ліміт входу. Інші пішли далі, відповідь надійде пізніше',
    'rm.n.waits.limitAt': '{bot}: ліміт входу до {at}. Інші пішли далі, відповідь надійде пізніше',
    'rm.n.waits.limitAtDay': '{bot}: ліміт входу до {time}, {date}. Інші пішли далі, відповідь надійде пізніше',
    'rm.n.waits.chat': '{bot}: триває відповідь в іншому чаті. Інші пішли далі, відповідь надійде пізніше', 'rm.n.waits.you': '{bot} чекає вашого повідомлення. Інші пішли далі',
    'rm.n.waits.other': '{bot} поки не відповідає. Інші пішли далі', 'rm.n.no.error': '{bot}: немає відповіді, рушій повідомив про помилку: {words}', 'rm.n.no.engine': '{bot}: рушій не запускається. {words}',
    'rm.n.no.paused': '{bot}: на паузі, на прохання іншого бота не відповідає', 'rm.n.no.budget': '{bot}: денний ліміт цього бота вичерпано', 'rm.n.no.spending': '{bot}: денний ліміт витрат вичерпано',
    'rm.n.no.adapter': '{bot}: робоче місце не знає кімнат. Оновіть його в «Робочих місцях»', 'rm.n.no.empty': '{bot}: відповідь порожня', 'rm.n.no.unknown': '{bot}: відповідь загубилася під час перезапуску. Запитайте ще раз',
    'rm.n.no.closed': '{bot}: чат бота видалено. З наступним повідомленням почнеться новий', 'rm.n.no.expired': '{bot}: робоче місце не взяло повідомлення за добу',
    'rm.n.no.other': '{bot}: немає відповіді. {words}',
    'rm.n.money': '{bot}: зупинено, гроші кімнати на сьогодні скінчилися', 'rm.n.no.provider': '{bot}: немає відповіді, постачальник моделі не відповідає',
    'rm.n.no.providerLimit': '{bot}: немає відповіді, ліміт постачальника вичерпано', 'rm.again': 'Запитати ще раз',
    // …(`rm.n.<code>`): who is here, the instructions, a new beginning — a divider —, what a bot has set
    'rm.n.joined': '{bot} тепер у кімнаті', 'rm.n.out': '{bot} більше не в кімнаті', 'rm.n.outLead': '{bot} більше не в кімнаті. Веде {lead}', 'rm.n.about': 'Вказівки всім змінено',
    'rm.n.aboutOff': 'Вказівки всім прибрано', 'rm.n.anew': 'почато заново · {time}', 'rm.n.anewUnder': 'Того, що вище, боти не пам’ятають',
    'rm.n.job': '{bot} ставить у розклад: «{name}», {when}', 'rm.n.jobAsleep': 'Зупинене робоче місце не розбудить', 'rm.n.jobWake': 'Нехай будить…',
    // A worker of a bot asks the owner
    'rm.wLeave': '{bot}: виконавець просить дозволу', 'rm.wAsks': '{bot}: виконавець запитує', 'rm.wPlan': '{bot}: план виконавця чекає рішення',
    // Who is at work
    'rm.w.thinks': '{bot} думає · {time}', 'rm.w.begins': '{bot} думає', 'rm.w.line': '{bot} чекає: одразу думають двоє', 'rm.w.lineOne': '{bot} чекає: другий думає в іншій кімнаті', 'rm.w.lineTwo': '{bot} чекає: двоє думають в інших кімнатах', 'rm.w.start': '{bot} чекає: робоче місце запускається',
    'rm.w.stopped': '{bot} чекає: робоче місце зупинено', 'rm.w.owner': '{bot} чекає на вас', 'rm.w.limit': '{bot}: ліміт входу',
    'rm.w.limitAt': '{bot}: ліміт входу до {at}', 'rm.w.limitAtDay': '{bot}: ліміт входу до {time}, {date}', 'rm.w.chat': '{bot}: триває відповідь в іншому чаті',
    'rm.w.busy': '{bot}: ще триває попереднє прохання', 'rm.w.pause': '{bot}: на паузі, чекає вашого повідомлення', 'rm.w.stood': '{bot}: ліміт входу тримається, чекає вашого повідомлення',
    'rm.w.budget': '{bot}: бюджет чату вичерпано, чекає вашого повідомлення', 'rm.w.spending': '{bot}: ліміт витрат', 'rm.w.settings': '{bot}: оновлюються налаштування',
    'rm.w.engine': '{bot}: рушій поки не запускається', 'rm.w.silent': '{bot} чекає: робоче місце не відповідає', 'rm.w.apart': '{bot}: виконавець працює', 'rm.w.apartYou': '{bot}: виконавець чекає на вас',
    'rm.w.stopping': '{bot}: зупиняється', 'rm.w.files': '{bot}: копіюються файли', 'rm.w.money': '{bot} відповість завтра: гроші кімнати на сьогодні скінчилися', 'rm.w.other': '{bot} чекає', 'rm.w.many': 'думають {a}, чекають {b}', 'rm.w.manyThink': 'думають {a}', 'rm.w.manyWait': 'чекають {b}',
    'rm.now': 'Хто зараз за роботою', 'rm.stopOne': 'Зупинити: {bot}', 'rm.stopAll': 'Зупинити всіх',
    // Who answers
    'rm.picks': 'Звернутися до бота', 'rm.a.label': 'Відповідають усі', 'rm.a.one': 'відповість {bot}', 'rm.a.only': 'відповість лише {bot}', 'rm.a.two': 'відповідять {a} і {b}', 'rm.a.onlyTwo': 'відповідять лише {a} і {b}',
    'rm.a.n.one': 'відповість {n} бот', 'rm.a.n.few': 'відповідять {n} боти', 'rm.a.n.many': 'відповідять {n} ботів', 'rm.a.n.other': 'відповідять {n} бота',
    'rm.a.cost2': 'приблизно вдвічі дорожче за одну відповідь', 'rm.a.cost3': 'приблизно втричі дорожче за одну відповідь', 'rm.a.cost4': 'приблизно вчетверо дорожче за одну відповідь',
    'rm.a.cost5': 'приблизно вп’ятеро дорожче за одну відповідь', 'rm.a.cost6': 'приблизно вшестеро дорожче за одну відповідь',
    'rm.a.short2': 'удвічі дорожче', 'rm.a.short3': 'утричі дорожче', 'rm.a.short4': 'учетверо дорожче', 'rm.a.short5': 'уп’ятеро дорожче', 'rm.a.short6': 'ушестеро дорожче', 'rm.a.nobody': 'такого бота тут немає, {who}',
    // The field, what is not sent yet
    'rm.c.every': 'всі', 'rm.c.pictures': 'У кімнату можна надіслати лише зображення', 'rm.c.many': 'Не більше {max} зображень: приберіть зайві', 'rm.c.big': 'Зображення разом завеликі: надішліть частину окремо', 'rm.c.nothing': 'Напишіть, що запитати',
    'rm.u.sending': 'надсилається', 'rm.u.offline': 'чекає мережі', 'rm.u.refused': 'не надіслано: {why}', 'rm.u.again': 'Повторити', 'rm.u.drop': 'Прибрати',
    // The members
    'rm.m.thinks': 'думає', 'rm.m.you': 'чекає на вас', 'rm.m.waits': 'чекає', 'rm.m.quiet': 'мовчить', 'rm.m.ask': 'Запитати', 'rm.m.askBot': 'Запитати: {bot}', 'rm.m.lead': 'Зробити ведучим', 'rm.m.open': 'Відкрити бота',
    'rm.m.today': 'Сьогодні', 'rm.m.unpriced': 'і більше: ціна не всіх моделей відома', 'rm.m.limit': 'Денний ліміт', 'rm.m.none': 'немає', 'rm.m.added': '{limit} + {added} на сьогодні', 'rm.m.noLimit': 'Без ліміту',
    'rm.m.range': 'Від 0 до {max}, не більше двох знаків після коми', 'rm.m.delete': 'Видалити кімнату', 'rm.m.deleted': 'Кімнату видалено',
    'rm.m.deleteAsk': 'Видалити кімнату «{room}»? Повідомлення і чати ботів у ній не повернути. Зроблене у файлах лишиться', 'rm.m.deleteBusy': 'Зараз перерветься робота: {who}', 'rm.m.worker': 'виконавець «{task}»',
    // How a run of the schedule ended (`rm.j.<status>`), why one did not go (`rm.j.no.<why>`)
    'rm.j.going': 'триває', 'rm.j.answered': 'відповідь', 'rm.j.quiet': 'нового немає', 'rm.j.failed': 'немає відповіді', 'rm.j.stands': 'кімната чекає на вас', 'rm.j.stopped': 'зупинено вами', 'rm.j.skipped': 'пропущено: {why}',
    'rm.j.no.busy': 'кімната була зайнята', 'rm.j.no.stands': 'кімната чекала на вас', 'rm.j.no.money': 'гроші на день скінчилися', 'rm.j.no.workspace': 'робоче місце зупинено', 'rm.j.no.paused': 'бот на паузі',
    'rm.j.no.spending': 'денний ліміт витрат', 'rm.j.no.off': 'боту не можна ставити собі завдання', 'rm.j.no.budget': 'денний ліміт бота', 'rm.j.no.day_limit': '48 запусків за добу', 'rm.j.no.out': 'бота не було в кімнаті',
    'rm.j.no.missed': 'сервер був вимкнений', 'rm.j.no.expired': 'не вийшло за 7 днів',
    // "Delete the room?" with the schedule and the files in it, each named once its part is there
    'rm.q.del': 'Видалити кімнату «{room}»?', 'rm.q.delJobs': 'Повідомлення, чати ботів і весь розклад не повернути.',
    'rm.q.delFiles': 'Повідомлення, чати ботів і надіслані файли не повернути, разом із папкою agentverse-files цієї кімнати, навіть якщо бот у ній щось правив.',
    'rm.q.delAll': 'Повідомлення, чати ботів, весь розклад і надіслані файли не повернути, разом із папкою agentverse-files цієї кімнати, навіть якщо бот у ній щось правив.',
    'rm.q.delKeep': 'Зроблене у файлах лишиться.', 'rm.q.delRest': 'Решта зробленого у файлах лишиться.', 'rm.q.delYes': 'Видалити',
    // A new room
    'rm.f.title': 'Нова кімната', 'rm.f.ws': 'Робоче місце', 'rm.f.name': 'Назва', 'rm.f.who': 'Хто в кімнаті, від 2 до 6', 'rm.f.create': 'Створити', 'rm.f.making': 'Створюємо…', 'rm.f.few': 'потрібні хоча б два боти',
    'rm.f.full': 'тут уже {max} кімнат', 'rm.f.old': 'спершу оновіть робоче місце', 'rm.f.six': 'у кімнаті не більше шести', 'rm.f.needWs': 'Виберіть робоче місце', 'rm.f.needName': 'Назвіть кімнату', 'rm.f.needBots': 'Позначте хоча б двох ботів',
    'rm.f.leads': 'Ведучий: {bot}', 'rm.f.lead': 'Ведучий відповідає, коли ви пишете без імені, і сам кличе інших',
    // An empty room, what cannot be read
    'rm.e.title': 'Напишіть перше повідомлення', 'rm.e.cost': 'Перша відповідь кожного бота дорожча: у нього починається новий чат',
    'rm.e.how': 'Відповість {lead} і сам покличе, кого потрібно. Одного бота запитайте на ім’я: @{bot}. Усіх — «@{every}» або перемикач унизу',
    'rm.x.load': 'Кімната не відкрилася: {why}', 'rm.x.old': 'Показано те, що прочитано раніше: {why}', 'rm.x.stopped': 'Робоче місце зупинено', 'rm.x.starting': 'Робоче місце запускається…', 'rm.x.wake': 'Повідомлення його розбудить',
    'rm.x.wsGone': 'Робочого місця {workspace} більше немає. Кімнату можна прочитати або видалити', 'rm.x.empty': 'Усіх ботів цієї кімнати видалили. Її можна прочитати або видалити',
    'rm.t.stopped': 'Робоче місце зупинено: прочитати можна, коли воно запущене', 'rm.t.gone': 'Цей чат бота видалено',
  },
  es: {
    // The feed
    'rm.lead': 'líder', 'rm.members': 'Participantes', 'rm.trace': 'Qué leyó e hizo el bot', 'rm.toAll': 'a todos', 'rm.late': 'respuesta tardía', 'rm.more': '{n} más',
    'rm.cut': 'Este es el principio. El texto entero está en el chat del bot', 'rm.sum': '{sum} por esta petición', 'rm.sumMore': '{sum} o más por esta petición: no se conoce el precio de todos los modelos',
    'rm.sumNone': 'no se conoce el precio de esta petición', 'rm.you': 'tú', 'rm.picture': 'Imagen {n}',
    'rm.sumTip': 'Tu mensaje y todo lo que los bots y sus ejecutores hicieron por él. Con una suscripción no se cobra nada: es lo que costaría según la tarifa',
    // Notes
    'rm.n.quiet': '{bot}: nada que añadir', 'rm.n.stopped': '{bot}: detuviste su trabajo', 'rm.n.stoppedAll': 'Detuviste la sala', 'rm.n.workspace': 'El puesto de trabajo se detuvo a mitad del trabajo',
    'rm.n.gone': '{bot}: se eliminó el bot, las respuestas quedan', 'rm.n.waits.owner': '{bot} te espera. Los demás siguieron, la respuesta llegará más tarde',
    'rm.n.waits.limit': '{bot}: límite del acceso. Los demás siguieron, la respuesta llegará más tarde',
    'rm.n.waits.limitAt': '{bot}: límite del acceso hasta las {at}. Los demás siguieron, la respuesta llegará más tarde',
    'rm.n.waits.limitAtDay': '{bot}: límite del acceso hasta las {time} del {date}. Los demás siguieron, la respuesta llegará más tarde',
    'rm.n.waits.chat': '{bot}: responde en otro chat. Los demás siguieron, la respuesta llegará más tarde', 'rm.n.waits.you': '{bot} espera un mensaje tuyo. Los demás siguieron',
    'rm.n.waits.other': '{bot} aún no responde. Los demás siguieron', 'rm.n.no.error': '{bot}: sin respuesta, el motor informó de un error: {words}', 'rm.n.no.engine': '{bot}: el motor no arranca. {words}',
    'rm.n.no.paused': '{bot}: en pausa, no responde a otro bot', 'rm.n.no.budget': '{bot}: el límite del día de este bot está agotado', 'rm.n.no.spending': '{bot}: el límite de gasto del día está agotado',
    'rm.n.no.adapter': '{bot}: el puesto de trabajo no conoce las salas. Actualízalo en Puestos de trabajo', 'rm.n.no.empty': '{bot}: respuesta vacía', 'rm.n.no.unknown': '{bot}: la respuesta se perdió en un reinicio. Pregunta otra vez',
    'rm.n.no.closed': '{bot}: se eliminó el chat del bot. Con el próximo mensaje empieza uno nuevo', 'rm.n.no.expired': '{bot}: el puesto de trabajo no tomó el mensaje en un día',
    'rm.n.no.other': '{bot}: sin respuesta. {words}',
    'rm.n.money': '{bot}: detenido, el dinero de la sala para hoy se agotó', 'rm.n.no.provider': '{bot}: sin respuesta, el proveedor del modelo no responde',
    'rm.n.no.providerLimit': '{bot}: sin respuesta, el límite del proveedor está agotado', 'rm.again': 'Preguntar otra vez',
    // …(`rm.n.<code>`): who is here, the instructions, a new beginning — a divider —, what a bot has set
    'rm.n.joined': '{bot} está ahora en la sala', 'rm.n.out': '{bot} ya no está en la sala', 'rm.n.outLead': '{bot} ya no está en la sala. Lidera {lead}', 'rm.n.about': 'Se cambiaron las instrucciones para todos',
    'rm.n.aboutOff': 'Se quitaron las instrucciones para todos', 'rm.n.anew': 'empezada de nuevo · {time}', 'rm.n.anewUnder': 'Los bots no recuerdan lo de arriba',
    'rm.n.job': '{bot} pone en el horario: «{name}», {when}', 'rm.n.jobAsleep': 'No despertará un puesto de trabajo detenido', 'rm.n.jobWake': 'Que lo despierte…',
    // A worker of a bot asks the owner
    'rm.wLeave': '{bot}: un ejecutor pide permiso', 'rm.wAsks': '{bot}: un ejecutor pregunta', 'rm.wPlan': '{bot}: el plan de un ejecutor espera tu decisión',
    // Who is at work
    'rm.w.thinks': '{bot} piensa · {time}', 'rm.w.begins': '{bot} piensa', 'rm.w.line': '{bot} espera: piensan dos a la vez', 'rm.w.lineOne': '{bot} espera: el segundo piensa en otra sala', 'rm.w.lineTwo': '{bot} espera: dos piensan en otras salas', 'rm.w.start': '{bot} espera: el puesto de trabajo arranca',
    'rm.w.stopped': '{bot} espera: el puesto de trabajo está detenido', 'rm.w.owner': '{bot} te espera', 'rm.w.limit': '{bot}: límite del acceso',
    'rm.w.limitAt': '{bot}: límite del acceso hasta las {at}', 'rm.w.limitAtDay': '{bot}: límite del acceso hasta las {time} del {date}', 'rm.w.chat': '{bot}: responde en otro chat',
    'rm.w.busy': '{bot}: sigue con la petición anterior', 'rm.w.pause': '{bot}: en pausa, espera un mensaje tuyo', 'rm.w.stood': '{bot}: sigue el límite del acceso, espera un mensaje tuyo',
    'rm.w.budget': '{bot}: presupuesto del chat agotado, espera un mensaje tuyo', 'rm.w.spending': '{bot}: límite de gasto', 'rm.w.settings': '{bot}: se actualizan los ajustes',
    'rm.w.engine': '{bot}: el motor aún no arranca', 'rm.w.silent': '{bot} espera: el puesto de trabajo no responde', 'rm.w.apart': '{bot}: un ejecutor trabaja', 'rm.w.apartYou': '{bot}: un ejecutor te espera',
    'rm.w.stopping': '{bot}: deteniéndose', 'rm.w.files': '{bot}: se copian los archivos', 'rm.w.money': '{bot} responderá mañana: el dinero de la sala para hoy se agotó', 'rm.w.other': '{bot} espera', 'rm.w.many': 'piensan {a}, esperan {b}', 'rm.w.manyThink': 'piensan {a}', 'rm.w.manyWait': 'esperan {b}',
    'rm.now': 'Quién trabaja ahora', 'rm.stopOne': 'Detener: {bot}', 'rm.stopAll': 'Detener a todos',
    // Who answers
    'rm.picks': 'Dirigirse a un bot', 'rm.a.label': 'Responden todos', 'rm.a.one': 'responde {bot}', 'rm.a.only': 'solo responde {bot}', 'rm.a.two': 'responden {a} y {b}', 'rm.a.onlyTwo': 'solo responden {a} y {b}',
    'rm.a.n.one': 'responde {n} bot', 'rm.a.n.few': 'responden {n} bots', 'rm.a.n.many': 'responden {n} bots', 'rm.a.n.other': 'responden {n} bots',
    'rm.a.cost2': 'cuesta unas dos veces lo que una respuesta', 'rm.a.cost3': 'cuesta unas tres veces lo que una respuesta', 'rm.a.cost4': 'cuesta unas cuatro veces lo que una respuesta',
    'rm.a.cost5': 'cuesta unas cinco veces lo que una respuesta', 'rm.a.cost6': 'cuesta unas seis veces lo que una respuesta',
    'rm.a.short2': 'el doble de caro', 'rm.a.short3': 'el triple de caro', 'rm.a.short4': 'cuatro veces más caro', 'rm.a.short5': 'cinco veces más caro', 'rm.a.short6': 'seis veces más caro', 'rm.a.nobody': 'aquí no hay ese bot, {who}',
    // The field, what is not sent yet
    'rm.c.every': 'todos', 'rm.c.pictures': 'A una sala solo se pueden enviar imágenes', 'rm.c.many': 'Como máximo {max} imágenes: quita las que sobran', 'rm.c.big': 'Las imágenes juntas son demasiado grandes: envía una parte aparte', 'rm.c.nothing': 'Escribe qué preguntar',
    'rm.u.sending': 'enviando', 'rm.u.offline': 'espera la red', 'rm.u.refused': 'sin enviar: {why}', 'rm.u.again': 'Repetir', 'rm.u.drop': 'Quitar',
    // The members
    'rm.m.thinks': 'piensa', 'rm.m.you': 'te espera', 'rm.m.waits': 'espera', 'rm.m.quiet': 'en silencio', 'rm.m.ask': 'Preguntar', 'rm.m.askBot': 'Preguntar: {bot}', 'rm.m.lead': 'Hacerlo líder', 'rm.m.open': 'Abrir el bot',
    'rm.m.today': 'Hoy', 'rm.m.unpriced': 'o más: no se conoce el precio de todos los modelos', 'rm.m.limit': 'Límite del día', 'rm.m.none': 'no hay', 'rm.m.added': '{limit} + {added} para hoy', 'rm.m.noLimit': 'Sin límite',
    'rm.m.range': 'De 0 a {max}, con dos decimales como máximo', 'rm.m.delete': 'Eliminar la sala', 'rm.m.deleted': 'Sala eliminada',
    'rm.m.deleteAsk': '¿Eliminar la sala «{room}»? Sus mensajes y los chats de los bots en ella no se pueden recuperar. Lo hecho en los archivos queda', 'rm.m.deleteBusy': 'Se interrumpirá el trabajo de: {who}', 'rm.m.worker': 'el ejecutor «{task}»',
    // How a run of the schedule ended (`rm.j.<status>`), why one did not go (`rm.j.no.<why>`)
    'rm.j.going': 'en curso', 'rm.j.answered': 'respuesta', 'rm.j.quiet': 'nada nuevo', 'rm.j.failed': 'sin respuesta', 'rm.j.stands': 'la sala te espera', 'rm.j.stopped': 'lo detuviste tú', 'rm.j.skipped': 'omitida: {why}',
    'rm.j.no.busy': 'la sala estaba ocupada', 'rm.j.no.stands': 'la sala te esperaba', 'rm.j.no.money': 'se agotó el dinero del día', 'rm.j.no.workspace': 'el puesto de trabajo está detenido', 'rm.j.no.paused': 'el bot está en pausa',
    'rm.j.no.spending': 'límite de gasto del día', 'rm.j.no.off': 'el bot no puede ponerse encargos', 'rm.j.no.budget': 'límite del día del bot', 'rm.j.no.day_limit': '48 ejecuciones en un día', 'rm.j.no.out': 'el bot no estaba en la sala',
    'rm.j.no.missed': 'el servidor estaba apagado', 'rm.j.no.expired': 'no salió en 7 días',
    // "Delete the room?" with the schedule and the files in it, each named once its part is there
    'rm.q.del': '¿Eliminar la sala «{room}»?', 'rm.q.delJobs': 'Los mensajes, los chats de los bots y todo el horario no se pueden recuperar.',
    'rm.q.delFiles': 'Los mensajes, los chats de los bots y los archivos enviados no se pueden recuperar, ni la carpeta agentverse-files de esta sala, aunque un bot haya editado algo en ella.',
    'rm.q.delAll': 'Los mensajes, los chats de los bots, todo el horario y los archivos enviados no se pueden recuperar, ni la carpeta agentverse-files de esta sala, aunque un bot haya editado algo en ella.',
    'rm.q.delKeep': 'Lo hecho en los archivos queda.', 'rm.q.delRest': 'Lo demás que se hizo en los archivos queda.', 'rm.q.delYes': 'Eliminar',
    // A new room
    'rm.f.title': 'Sala nueva', 'rm.f.ws': 'Puesto de trabajo', 'rm.f.name': 'Nombre', 'rm.f.who': 'Quién está en la sala, de 2 a 6', 'rm.f.create': 'Crear', 'rm.f.making': 'Creando…', 'rm.f.few': 'hacen falta al menos dos bots',
    'rm.f.full': 'aquí ya hay {max} salas', 'rm.f.old': 'primero actualiza el puesto de trabajo', 'rm.f.six': 'no más de seis en una sala', 'rm.f.needWs': 'Elige un puesto de trabajo', 'rm.f.needName': 'Ponle nombre a la sala', 'rm.f.needBots': 'Marca al menos dos bots',
    'rm.f.leads': 'Líder: {bot}', 'rm.f.lead': 'El líder responde cuando escribes sin nombre, y llama él mismo a los demás',
    // An empty room, what cannot be read
    'rm.e.title': 'Escribe el primer mensaje', 'rm.e.cost': 'La primera respuesta de cada bot cuesta más: empieza un chat nuevo para él',
    'rm.e.how': 'Responde {lead} y llama a quien haga falta. Para preguntar a uno, escribe su nombre: @{bot}. A todos, con «@{every}» o el interruptor de abajo',
    'rm.x.load': 'La sala no se abrió: {why}', 'rm.x.old': 'Se muestra lo que se leyó antes: {why}', 'rm.x.stopped': 'El puesto de trabajo está detenido', 'rm.x.starting': 'El puesto de trabajo arranca…', 'rm.x.wake': 'Un mensaje lo despierta',
    'rm.x.wsGone': 'El puesto de trabajo {workspace} ya no existe. La sala se puede leer o eliminar', 'rm.x.empty': 'Se eliminaron todos los bots de esta sala. Se puede leer o eliminar',
    'rm.t.stopped': 'El puesto de trabajo está detenido: se puede leer cuando funciona', 'rm.t.gone': 'Este chat del bot se eliminó',
  },
});
