import { defineMessages } from '../define';

// Files of any kind with a message in a chat of a workspace (ChatFiles.svelte, SentFiles.svelte, chatFiles.svelte.ts). What a file in the field says is what it
// says in a room (roomsFiles.ts); the words of a file under an answer — a size, a download, one that is gone — are those of answerfiles.ts.
export default defineMessages({
  en: {
    'cf.attach': 'Attach a file', 'cf.empty': 'Write the first message. Attach any file with the clip; Enter sends, Shift+Enter is a new line.', 'cf.files': 'Files of the message',
    'cf.gone': 'it is not in the workspace any more',
    'cf.far': '{size} · {n}\u00a0%', 'cf.farOffline': '{size} · waiting for the network',
    'cf.w.files': 'Goes by itself once the files are uploaded', 'cf.w.offline': 'Waiting for the network', 'cf.w.laying': 'The files are being put into the workspace', 'cf.w.behind': 'Goes after what was written before it', 'cf.w.going': 'Sending…',
    'cf.w.stands': 'The workspace is stopped. The message goes by itself once it runs', 'cf.w.starts': 'The workspace is starting. The message goes by itself', 'cf.w.silent': 'The workspace does not answer. The message goes by itself once it does',
    'cf.back': 'Do not send', 'cf.later': 'not with files', 'cf.first': 'The message with files goes first. Not to wait for it, press “Do not send”',
    'cf.noPictures': 'Not sent: the app was closed, and the pictures were lost with it. Add them again', 'cf.went': 'The message with files has gone: {chat}', 'cf.notSent': '{chat}: the message was not sent. {why}',
    'cf.r.no_space': 'There is no space left on the disk of the workspace. Free some and send again', 'cf.r.gone_chat': 'This chat is not in the workspace any more', 'cf.freed': 'Upload again', 'cf.copy': 'Copy the words', 'cf.editLost': 'The page was loaded anew, and the edit was lost. If you send this, it goes as a new message',
  },
  ru: {
    'cf.attach': 'Прикрепить файл', 'cf.empty': 'Напиши первое сообщение. Любой файл — скрепкой; Enter отправляет, Shift+Enter — новая строка.', 'cf.files': 'Файлы сообщения',
    'cf.gone': 'его больше нет в рабочем месте',
    'cf.far': '{size} · {n}\u00a0%', 'cf.farOffline': '{size} · ждёт сети',
    'cf.w.files': 'Уйдёт само, когда файлы загрузятся', 'cf.w.offline': 'Ждёт сети', 'cf.w.laying': 'Файлы кладутся в рабочее место', 'cf.w.behind': 'Уйдёт после того, что написано раньше', 'cf.w.going': 'Отправляется…',
    'cf.w.stands': 'Рабочее место остановлено. Сообщение уйдёт само, когда оно запустится', 'cf.w.starts': 'Рабочее место запускается. Сообщение уйдёт само', 'cf.w.silent': 'Рабочее место не отвечает. Сообщение уйдёт само, когда ответит',
    'cf.back': 'Не отправлять', 'cf.later': 'с файлами нельзя', 'cf.first': 'Сначала уйдёт сообщение с файлами. Чтобы его не ждать, нажмите «Не отправлять»',
    'cf.noPictures': 'Не отправлено: приложение закрылось, и картинки пропали вместе с ним. Приложите их снова', 'cf.went': 'Сообщение с файлами ушло: {chat}', 'cf.notSent': '{chat}: сообщение не отправлено. {why}',
    'cf.r.no_space': 'В рабочем месте кончилось место на диске. Освободите его и отправьте снова', 'cf.r.gone_chat': 'Этого чата в рабочем месте больше нет', 'cf.freed': 'Загрузить снова', 'cf.copy': 'Скопировать слова', 'cf.editLost': 'Страница открылась заново, и правка не сохранилась. Если отправить, уйдёт новое сообщение',
  },
  uk: {
    'cf.attach': 'Прикріпити файл', 'cf.empty': 'Напиши перше повідомлення. Будь-який файл — скріпкою; Enter надсилає, Shift+Enter — новий рядок.', 'cf.files': 'Файли повідомлення',
    'cf.gone': 'його більше немає в робочому місці',
    'cf.far': '{size} · {n}\u00a0%', 'cf.farOffline': '{size} · чекає мережі',
    'cf.w.files': 'Піде саме, коли файли завантажаться', 'cf.w.offline': 'Чекає мережі', 'cf.w.laying': 'Файли кладуться в робоче місце', 'cf.w.behind': 'Піде після того, що написано раніше', 'cf.w.going': 'Надсилається…',
    'cf.w.stands': 'Робоче місце зупинено. Повідомлення піде саме, коли воно запуститься', 'cf.w.starts': 'Робоче місце запускається. Повідомлення піде саме', 'cf.w.silent': 'Робоче місце не відповідає. Повідомлення піде саме, коли відповість',
    'cf.back': 'Не надсилати', 'cf.later': 'з файлами не можна', 'cf.first': 'Спершу піде повідомлення з файлами. Щоб його не чекати, натисніть «Не надсилати»',
    'cf.noPictures': 'Не надіслано: застосунок закрився, і картинки пропали разом з ним. Додайте їх знову', 'cf.went': 'Повідомлення з файлами пішло: {chat}', 'cf.notSent': '{chat}: повідомлення не надіслано. {why}',
    'cf.r.no_space': 'У робочому місці скінчилося місце на диску. Звільніть його й надішліть знову', 'cf.r.gone_chat': 'Цього чату в робочому місці більше немає', 'cf.freed': 'Завантажити знову', 'cf.copy': 'Скопіювати слова', 'cf.editLost': 'Сторінка відкрилася заново, і правку не збережено. Якщо надіслати, піде нове повідомлення',
  },
  es: {
    'cf.attach': 'Adjuntar archivo', 'cf.empty': 'Escribe el primer mensaje. Cualquier archivo con el clip; Enter envía, Shift+Enter es una línea nueva.', 'cf.files': 'Archivos del mensaje',
    'cf.gone': 'ya no está en el espacio de trabajo',
    'cf.far': '{size} · {n}\u00a0%', 'cf.farOffline': '{size} · espera la red',
    'cf.w.files': 'Saldrá solo cuando se suban los archivos', 'cf.w.offline': 'Espera la red', 'cf.w.laying': 'Los archivos se copian al espacio de trabajo', 'cf.w.behind': 'Saldrá después de lo que escribiste antes', 'cf.w.going': 'Enviando…',
    'cf.w.stands': 'El espacio de trabajo está detenido. El mensaje saldrá solo cuando arranque', 'cf.w.starts': 'El espacio de trabajo está arrancando. El mensaje saldrá solo', 'cf.w.silent': 'El espacio de trabajo no responde. El mensaje saldrá solo cuando responda',
    'cf.back': 'No enviar', 'cf.later': 'con archivos no se puede', 'cf.first': 'Primero sale el mensaje con archivos. Para no esperarlo, pulsa «No enviar»',
    'cf.noPictures': 'No enviado: la app se cerró y las imágenes se perdieron con ella. Añádelas de nuevo', 'cf.went': 'Salió el mensaje con archivos: {chat}', 'cf.notSent': '{chat}: el mensaje no se envió. {why}',
    'cf.r.no_space': 'No queda espacio en el disco del espacio de trabajo. Libera algo y envía de nuevo', 'cf.r.gone_chat': 'Este chat ya no está en el espacio de trabajo', 'cf.freed': 'Subir de nuevo', 'cf.copy': 'Copiar el texto', 'cf.editLost': 'La página se cargó de nuevo y la edición se perdió. Si envías esto, saldrá como mensaje nuevo',
  },
});
