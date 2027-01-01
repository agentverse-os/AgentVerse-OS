import { defineMessages } from '../define';

// "Room": the words of its panel — the name, who is here, the instructions for all, "Start over" —, of its questions and of what pops up after a press. They
// come with the room (rooms/say.ts). The notes of the feed (`rm.n.joined`, `rm.n.out`, …) and "Delete the room?" (`rm.q.del…`) are in rooms.ts, the refusals
// (`rm.r.full`: six bots, no more) in i18n/messages/rooms.ts, what the bot's panel says of the instructions in i18n/messages/roomsEdit.ts. The schedule and the
// files are named in a question only when their part is there: `rm.q.anewKeep` neither, `…Jobs`, `…Files`, `…All`.
export default defineMessages({
  en: {
    // The panel
    'rm.m.title': 'Room', 'rm.m.name': 'Name', 'rm.m.add': 'Add a bot', 'rm.m.addHint': 'A new bot reads the last 40 messages when it is asked for the first time. Until then it costs nothing',
    'rm.m.remembers': 'remembers the former talk', 'rm.m.noOthers': 'There are no other bots in {workspace}', 'rm.m.out': 'Take out of the room', 'rm.m.outLast': 'the last one in the room',
    'rm.m.about': 'Instructions for all', 'rm.m.change': 'change', 'rm.m.unsaved': 'not saved', 'rm.m.unseen': 'the bots do not see them yet',
    'rm.m.aboutHint': 'Each bot reads them with its next answer. To take them away, empty the field', 'rm.m.over': 'Characters over the limit: {n}', 'rm.m.aboutNow': 'These hold now: they were saved on another device. “Save” puts yours in their place', 'rm.m.anew': 'Begin anew',
    // The questions
    'rm.q.out': '{bot}: take out of the room?', 'rm.q.busy': 'Work that will be cut off now: {who}. What was done in files stays.', 'rm.q.lead': 'The room will be led by {lead}.',
    'rm.q.back': 'The bot can be brought back at any time: it remembers this talk. It does not go on by itself with what was cut off: ask again.', 'rm.q.outYes': 'Take out', 'rm.q.anew': 'Begin anew?',
    'rm.q.anewLose': 'The bots will forget this talk for good, and “What the bot read and did” will not open at the former answers any more. A new chat begins for each of them, its first answer will cost more.',
    'rm.q.anewKeep': 'What stays: the messages in the feed, the members, the instructions, the tasks, the workers’ chats and what the bots have written down in their memory.',
    'rm.q.anewKeepJobs': 'What stays: the messages in the feed, the members, the instructions, the schedule, the tasks, the workers’ chats and what the bots have written down in their memory.',
    'rm.q.anewKeepFiles': 'What stays: the messages in the feed, the members, the instructions, the files, the tasks, the workers’ chats and what the bots have written down in their memory.',
    'rm.q.anewKeepAll': 'What stays: the messages in the feed, the members, the instructions, the schedule, the files, the tasks, the workers’ chats and what the bots have written down in their memory.', 'rm.q.anewUnsent': 'What has not been sent yet will come into the new talk.', 'rm.q.left': 'What the bots have left running will stop too: {who}.',
    // The room itself: a former answer behind a new beginning, a room without bots
    'rm.t.anew': 'The room has begun anew: the bot does not have this chat any more', 'rm.x.emptyAdd': 'All bots of this room were deleted. Add a bot, and it can be written in again',
    // What pops up (one who has gone and led nobody: `rm.n.out`)
    'rm.o.outLead': '{bot} is no longer in the room, {lead} leads', 'rm.o.back': 'Bring back', 'rm.o.saved': 'The instructions are saved', 'rm.o.former': 'Back to the former ones', 'rm.o.unsaved': 'The instructions are not saved',
    'rm.o.cleared': 'The instructions are taken away', 'rm.o.look': 'Compare', 'rm.o.dropped': 'What you typed is put away', 'rm.o.nameUnsaved': 'The name is not saved',
  },
  ru: {
    // The panel
    'rm.m.title': 'Комната', 'rm.m.name': 'Название', 'rm.m.add': 'Добавить бота', 'rm.m.addHint': 'Новый бот прочтёт последние 40 сообщений, когда его впервые спросят. До этого он ничего не стоит',
    'rm.m.remembers': 'помнит прежний разговор', 'rm.m.noOthers': 'Других ботов в {workspace} нет', 'rm.m.out': 'Убрать из комнаты', 'rm.m.outLast': 'последний в комнате',
    'rm.m.about': 'Указания всем', 'rm.m.change': 'изменить', 'rm.m.unsaved': 'не сохранено', 'rm.m.unseen': 'боты их ещё не видят',
    'rm.m.aboutHint': 'Каждый бот прочтёт их со своим следующим ответом. Чтобы убрать, очистите поле', 'rm.m.over': 'Лишних знаков: {n}', 'rm.m.aboutNow': 'Сейчас действуют эти: их сохранили на другом устройстве. «Сохранить» заменит их вашими', 'rm.m.anew': 'Начать заново',
    // The questions
    'rm.q.out': '{bot}: убрать из комнаты?', 'rm.q.busy': 'Сейчас прервётся работа: {who}. Сделанное в файлах останется.', 'rm.q.lead': 'Вести комнату будет {lead}.',
    'rm.q.back': 'Вернуть бота можно когда угодно: этот разговор он помнит. Прерванное сам не продолжит: спросите снова.', 'rm.q.outYes': 'Убрать', 'rm.q.anew': 'Начать заново?',
    'rm.q.anewLose': 'Боты забудут этот разговор насовсем, и «Что бот читал и делал» у прежних ответов больше не откроется. У каждого начнётся новый чат, первый ответ будет дороже.',
    'rm.q.anewKeep': 'Останутся сообщения в ленте, участники, указания, задачи, чаты исполнителей и то, что боты записали в свою память.',
    'rm.q.anewKeepJobs': 'Останутся сообщения в ленте, участники, указания, расписание, задачи, чаты исполнителей и то, что боты записали в свою память.',
    'rm.q.anewKeepFiles': 'Останутся сообщения в ленте, участники, указания, файлы, задачи, чаты исполнителей и то, что боты записали в свою память.',
    'rm.q.anewKeepAll': 'Останутся сообщения в ленте, участники, указания, расписание, файлы, задачи, чаты исполнителей и то, что боты записали в свою память.', 'rm.q.anewUnsent': 'Что ещё не отправлено, придёт уже в новый разговор.', 'rm.q.left': 'Остановится и то, что боты оставили запущенным: {who}.',
    // The room itself: a former answer behind a new beginning, a room without bots
    'rm.t.anew': 'Комнату начали заново: этого чата у бота больше нет', 'rm.x.emptyAdd': 'Всех ботов этой комнаты удалили. Добавьте бота, и в неё снова можно писать',
    // What pops up (one who has gone and led nobody: `rm.n.out`)
    'rm.o.outLead': '{bot} больше не в комнате, ведёт {lead}', 'rm.o.back': 'Вернуть', 'rm.o.saved': 'Указания сохранены', 'rm.o.former': 'Вернуть прежние', 'rm.o.unsaved': 'Указания не сохранены',
    'rm.o.cleared': 'Указания убраны', 'rm.o.look': 'Сверить', 'rm.o.dropped': 'Набранное убрано', 'rm.o.nameUnsaved': 'Название не сохранено',
  },
  uk: {
    // The panel
    'rm.m.title': 'Кімната', 'rm.m.name': 'Назва', 'rm.m.add': 'Додати бота', 'rm.m.addHint': 'Новий бот прочитає останні 40 повідомлень, коли його вперше запитають. До того він нічого не коштує',
    'rm.m.remembers': 'пам’ятає попередню розмову', 'rm.m.noOthers': 'Інших ботів у {workspace} немає', 'rm.m.out': 'Прибрати з кімнати', 'rm.m.outLast': 'останній у кімнаті',
    'rm.m.about': 'Вказівки всім', 'rm.m.change': 'змінити', 'rm.m.unsaved': 'не збережено', 'rm.m.unseen': 'боти їх ще не бачать',
    'rm.m.aboutHint': 'Кожен бот прочитає їх зі своєю наступною відповіддю. Щоб прибрати, очистьте поле', 'rm.m.over': 'Зайвих знаків: {n}', 'rm.m.aboutNow': 'Зараз діють ці: їх зберегли на іншому пристрої. «Зберегти» замінить їх вашими', 'rm.m.anew': 'Почати заново',
    // The questions
    'rm.q.out': '{bot}: прибрати з кімнати?', 'rm.q.busy': 'Зараз перерветься робота: {who}. Зроблене у файлах лишиться.', 'rm.q.lead': 'Вестиме кімнату {lead}.',
    'rm.q.back': 'Повернути бота можна будь-коли: цю розмову він пам’ятає. Перерване сам не продовжить: запитайте знову.', 'rm.q.outYes': 'Прибрати', 'rm.q.anew': 'Почати заново?',
    'rm.q.anewLose': 'Боти забудуть цю розмову назавжди, і «Що бот читав і робив» у попередніх відповідей більше не відкриється. У кожного почнеться новий чат, перша відповідь буде дорожчою.',
    'rm.q.anewKeep': 'Лишаться повідомлення у стрічці, учасники, вказівки, задачі, чати виконавців і те, що боти записали у свою пам’ять.',
    'rm.q.anewKeepJobs': 'Лишаться повідомлення у стрічці, учасники, вказівки, розклад, задачі, чати виконавців і те, що боти записали у свою пам’ять.',
    'rm.q.anewKeepFiles': 'Лишаться повідомлення у стрічці, учасники, вказівки, файли, задачі, чати виконавців і те, що боти записали у свою пам’ять.',
    'rm.q.anewKeepAll': 'Лишаться повідомлення у стрічці, учасники, вказівки, розклад, файли, задачі, чати виконавців і те, що боти записали у свою пам’ять.', 'rm.q.anewUnsent': 'Що ще не надіслано, прийде вже в нову розмову.', 'rm.q.left': 'Зупиниться й те, що боти лишили запущеним: {who}.',
    // The room itself: a former answer behind a new beginning, a room without bots
    'rm.t.anew': 'Кімнату почали заново: цього чату в бота більше немає', 'rm.x.emptyAdd': 'Усіх ботів цієї кімнати видалили. Додайте бота, і в неї знову можна писати',
    // What pops up (one who has gone and led nobody: `rm.n.out`)
    'rm.o.outLead': '{bot} більше не в кімнаті, веде {lead}', 'rm.o.back': 'Повернути', 'rm.o.saved': 'Вказівки збережено', 'rm.o.former': 'Повернути попередні', 'rm.o.unsaved': 'Вказівки не збережено',
    'rm.o.cleared': 'Вказівки прибрано', 'rm.o.look': 'Звірити', 'rm.o.dropped': 'Набране прибрано', 'rm.o.nameUnsaved': 'Назву не збережено',
  },
  es: {
    // The panel
    'rm.m.title': 'Sala', 'rm.m.name': 'Nombre', 'rm.m.add': 'Añadir un bot', 'rm.m.addHint': 'Un bot nuevo lee los últimos 40 mensajes cuando le preguntan por primera vez. Hasta entonces no cuesta nada',
    'rm.m.remembers': 'recuerda la charla anterior', 'rm.m.noOthers': 'No hay otros bots en {workspace}', 'rm.m.out': 'Quitar de la sala', 'rm.m.outLast': 'el último de la sala',
    'rm.m.about': 'Instrucciones para todos', 'rm.m.change': 'cambiar', 'rm.m.unsaved': 'sin guardar', 'rm.m.unseen': 'los bots aún no las ven',
    'rm.m.aboutHint': 'Cada bot las lee con su próxima respuesta. Para quitarlas, vacía el campo', 'rm.m.over': 'Caracteres de más: {n}', 'rm.m.aboutNow': 'Ahora valen estas: se guardaron en otro dispositivo. «Guardar» las cambia por las tuyas', 'rm.m.anew': 'Empezar de nuevo',
    // The questions
    'rm.q.out': '{bot}: ¿quitar de la sala?', 'rm.q.busy': 'Se interrumpirá el trabajo de: {who}. Lo hecho en los archivos queda.', 'rm.q.lead': 'Liderará la sala {lead}.',
    'rm.q.back': 'El bot puede volver cuando quieras: recuerda esta charla. No sigue solo con lo interrumpido: pregúntale otra vez.', 'rm.q.outYes': 'Quitar', 'rm.q.anew': '¿Empezar de nuevo?',
    'rm.q.anewLose': 'Los bots olvidarán esta charla para siempre, y «Qué leyó e hizo el bot» ya no se abrirá en las respuestas anteriores. Para cada uno empieza un chat nuevo, su primera respuesta costará más.',
    'rm.q.anewKeep': 'Quedan los mensajes de la sala, los participantes, las instrucciones, las tareas, los chats de los ejecutores y lo que los bots apuntaron en su memoria.',
    'rm.q.anewKeepJobs': 'Quedan los mensajes de la sala, los participantes, las instrucciones, el horario, las tareas, los chats de los ejecutores y lo que los bots apuntaron en su memoria.',
    'rm.q.anewKeepFiles': 'Quedan los mensajes de la sala, los participantes, las instrucciones, los archivos, las tareas, los chats de los ejecutores y lo que los bots apuntaron en su memoria.',
    'rm.q.anewKeepAll': 'Quedan los mensajes de la sala, los participantes, las instrucciones, el horario, los archivos, las tareas, los chats de los ejecutores y lo que los bots apuntaron en su memoria.', 'rm.q.anewUnsent': 'Lo que aún no se ha enviado llegará ya a la charla nueva.', 'rm.q.left': 'También se detendrá lo que los bots dejaron en marcha: {who}.',
    // The room itself: a former answer behind a new beginning, a room without bots
    'rm.t.anew': 'La sala empezó de nuevo: el bot ya no tiene este chat', 'rm.x.emptyAdd': 'Se eliminaron todos los bots de esta sala. Añade uno y se podrá escribir en ella otra vez',
    // What pops up (one who has gone and led nobody: `rm.n.out`)
    'rm.o.outLead': '{bot} ya no está en la sala, lidera {lead}', 'rm.o.back': 'Traer de vuelta', 'rm.o.saved': 'Instrucciones guardadas', 'rm.o.former': 'Volver a las anteriores', 'rm.o.unsaved': 'Las instrucciones no se guardaron',
    'rm.o.cleared': 'Instrucciones quitadas', 'rm.o.look': 'Comparar', 'rm.o.dropped': 'Se quitó lo escrito', 'rm.o.nameUnsaved': 'El nombre no se guardó',
  },
});
