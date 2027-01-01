import { defineMessages } from '../define';

// The part "Files" of the rooms: the words of a file on its way and in the feed, of a store that is full, of a link in an answer. They come with the room
// (rooms/say.ts); what a file says in the field, in a room and in a chat of a workspace, is in i18n/messages/roomsFiles.ts. The refusals as whole sentences
// (`rm.r.full_cap`, `rm.r.full_disk`, `rm.r.gone_file`) are in i18n/messages/rooms.ts; `rm.fl.cap` and `rm.fl.disk` are the same behind "not sent: "
// (`rm.u.refused`), so they begin small; so do the reasons of `rm.fl.noLink`. What is said of a message outside its room is in i18n/messages/roomsFiles.ts.
export default defineMessages({
  en: {
    // On its way
    'rm.fl.behind': 'goes after the message above', 'rm.fl.alone': 'no room for a copy on this device: keep the app open until it is sent', 'rm.u.dropped': 'taken back', 'rm.u.bring': 'Bring back',
    'rm.fl.sending': 'sending · {n}\u00a0%', 'rm.fl.offline': 'waiting for the network · {n}\u00a0%', 'rm.fl.cap': 'the 4 GB kept for the files of all rooms are used up', 'rm.fl.disk': 'less than 2 GB is left on the server’s disk',
    'rm.fl.freeAsk.one': 'Delete the files older than {n} day from all rooms?', 'rm.fl.freeAsk.few': 'Delete the files older than {n} days from all rooms?',
    'rm.fl.freeAsk.many': 'Delete the files older than {n} days from all rooms?', 'rm.fl.freeAsk.other': 'Delete the files older than {n} days from all rooms?', 'rm.fl.freeLose': 'The messages stay, these files cannot be opened any more',
    // The feed
    'rm.fl.noSuch': 'there is no such file', 'rm.fl.isDir': 'it is a folder', 'rm.fl.stands': 'the workspace is stopped', 'rm.fl.silent': 'the workspace does not answer',
    'rm.fl.noDir': 'The file does not open: the folder this bot works in is not known now', 'rm.fl.noLink': 'The file did not download: {why}',
  },
  ru: {
    // On its way
    'rm.fl.behind': 'уйдёт после сообщения выше', 'rm.fl.alone': 'на устройстве нет места для копии: не закрывайте приложение, пока не уйдёт', 'rm.u.dropped': 'убрано', 'rm.u.bring': 'Вернуть',
    'rm.fl.sending': 'отправляется · {n}\u00a0%', 'rm.fl.offline': 'ждёт сети · {n}\u00a0%', 'rm.fl.cap': 'кончились 4 ГБ, отведённые файлам всех комнат', 'rm.fl.disk': 'на диске сервера осталось меньше 2 ГБ',
    'rm.fl.freeAsk.one': 'Удалить из всех комнат файлы старше {n} дня?', 'rm.fl.freeAsk.few': 'Удалить из всех комнат файлы старше {n} дней?',
    'rm.fl.freeAsk.many': 'Удалить из всех комнат файлы старше {n} дней?', 'rm.fl.freeAsk.other': 'Удалить из всех комнат файлы старше {n} дня?', 'rm.fl.freeLose': 'Сообщения останутся, открыть эти файлы будет нельзя',
    // The feed
    'rm.fl.noSuch': 'такого файла нет', 'rm.fl.isDir': 'это папка', 'rm.fl.stands': 'рабочее место остановлено', 'rm.fl.silent': 'рабочее место не отвечает',
    'rm.fl.noDir': 'Файл не открыть: папка, где работает этот бот, сейчас неизвестна', 'rm.fl.noLink': 'Файл не скачался: {why}',
  },
  uk: {
    // On its way
    'rm.fl.behind': 'піде після повідомлення вище', 'rm.fl.alone': 'на пристрої немає місця для копії: не закривайте застосунок, доки не піде', 'rm.u.dropped': 'прибрано', 'rm.u.bring': 'Повернути',
    'rm.fl.sending': 'надсилається · {n}\u00a0%', 'rm.fl.offline': 'чекає мережі · {n}\u00a0%', 'rm.fl.cap': 'скінчилися 4 ГБ, відведені файлам усіх кімнат', 'rm.fl.disk': 'на диску сервера лишилося менше 2 ГБ',
    'rm.fl.freeAsk.one': 'Видалити з усіх кімнат файли, старші за {n} день?', 'rm.fl.freeAsk.few': 'Видалити з усіх кімнат файли, старші за {n} дні?',
    'rm.fl.freeAsk.many': 'Видалити з усіх кімнат файли, старші за {n} днів?', 'rm.fl.freeAsk.other': 'Видалити з усіх кімнат файли, старші за {n} дня?', 'rm.fl.freeLose': 'Повідомлення лишаться, відкрити ці файли буде не можна',
    // The feed
    'rm.fl.noSuch': 'такого файлу немає', 'rm.fl.isDir': 'це папка', 'rm.fl.stands': 'робоче місце зупинено', 'rm.fl.silent': 'робоче місце не відповідає',
    'rm.fl.noDir': 'Файл не відкрити: папка, де працює цей бот, зараз невідома', 'rm.fl.noLink': 'Файл не завантажився: {why}',
  },
  es: {
    // On its way
    'rm.fl.behind': 'irá tras el mensaje de arriba', 'rm.fl.alone': 'no hay sitio para una copia en este dispositivo: no cierres la app hasta que se envíe', 'rm.u.dropped': 'quitado', 'rm.u.bring': 'Recuperar',
    'rm.fl.sending': 'enviando · {n}\u00a0%', 'rm.fl.offline': 'espera la red · {n}\u00a0%', 'rm.fl.cap': 'se agotaron los 4 GB para los archivos de todas las salas', 'rm.fl.disk': 'quedan menos de 2 GB en el disco del servidor',
    'rm.fl.freeAsk.one': '¿Eliminar de todas las salas los archivos de hace más de {n} día?', 'rm.fl.freeAsk.few': '¿Eliminar de todas las salas los archivos de hace más de {n} días?',
    'rm.fl.freeAsk.many': '¿Eliminar de todas las salas los archivos de hace más de {n} días?', 'rm.fl.freeAsk.other': '¿Eliminar de todas las salas los archivos de hace más de {n} días?', 'rm.fl.freeLose': 'Los mensajes quedan, esos archivos ya no se podrán abrir',
    // The feed
    'rm.fl.noSuch': 'no existe ese archivo', 'rm.fl.isDir': 'es una carpeta', 'rm.fl.stands': 'el espacio de trabajo está detenido', 'rm.fl.silent': 'el espacio de trabajo no responde',
    'rm.fl.noDir': 'No se puede abrir el archivo: no se sabe ahora en qué carpeta trabaja este bot', 'rm.fl.noLink': 'El archivo no se descargó: {why}',
  },
});
