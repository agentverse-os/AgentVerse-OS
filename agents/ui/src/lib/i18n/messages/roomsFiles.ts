import { defineMessages } from '../define';

// The part "Files" of the rooms: what the main chunk says of a message that has not reached its room, where that room is not on the screen — its row in "Bots", a
// notice at the start of the app —, and a refusal of the page's own: a file this device cannot read any more. And what a file says in the field, for the chats of
// the workspaces have it too. The other words of the files in the room itself come with it: i18n/lazy/roomsFiles.ts.
export default defineMessages({
  en: {
    'rm.row.sending': 'your message is on its way', 'rm.row.offline': 'your message waits for the network', 'rm.row.refused': 'your message was not sent', 'rm.row.notSent': '{room}: your message was not sent. {why}',
    'rm.row.cut': 'The app was closed before it left. What you wrote is in the field of the room',
    'rm.r.lost_file': 'The file could not be read on this device: choose it again',
    // A file in the field, there and in a chat of a workspace: why it cannot go; what would make room for it on the host
    'rm.fl.big': '{size}, and up to 50 MB can be sent', 'rm.fl.empty': 'an empty file', 'rm.fl.folder': 'a folder cannot be sent', 'rm.fl.fix': 'Take out the file that does not fit',
    'rm.fl.many': '{max} files at most', 'rm.fl.lost': 'could not be read here: choose it again', 'rm.fl.heavy': 'More than 100 MB together: send some of them apart',
    'rm.fl.free': 'Delete old files · {size}', 'rm.fl.noOld': 'there are no old files: delete a room you do not need, “{room}” takes the most — {size}', 'rm.fl.gone': 'the file is deleted',
  },
  ru: {
    'rm.row.sending': 'ваше сообщение отправляется', 'rm.row.offline': 'ваше сообщение ждёт сети', 'rm.row.refused': 'сообщение не отправлено', 'rm.row.notSent': '{room}: сообщение не отправлено. {why}',
    'rm.row.cut': 'Приложение закрылось раньше, чем оно ушло. Всё набранное — в поле комнаты',
    'rm.r.lost_file': 'Файл не прочитался на этом устройстве: выберите его снова',
    // A file in the field, there and in a chat of a workspace: why it cannot go; what would make room for it on the host
    'rm.fl.big': '{size}, а можно до 50 МБ', 'rm.fl.empty': 'пустой файл', 'rm.fl.folder': 'папку послать нельзя', 'rm.fl.fix': 'Уберите файл, который не подходит',
    'rm.fl.many': 'Не больше {max} файлов', 'rm.fl.lost': 'не прочитался здесь: выберите его снова', 'rm.fl.heavy': 'Вместе больше 100 МБ: пошлите часть отдельно',
    'rm.fl.free': 'Удалить старые файлы · {size}', 'rm.fl.noOld': 'старых файлов нет: удалите ненужную комнату, больше всего занимает «{room}» — {size}', 'rm.fl.gone': 'файл удалён',
  },
  uk: {
    'rm.row.sending': 'ваше повідомлення надсилається', 'rm.row.offline': 'ваше повідомлення чекає мережі', 'rm.row.refused': 'повідомлення не надіслано', 'rm.row.notSent': '{room}: повідомлення не надіслано. {why}',
    'rm.row.cut': 'Застосунок закрився раніше, ніж воно пішло. Усе набране — в полі кімнати',
    'rm.r.lost_file': 'Файл не прочитався на цьому пристрої: виберіть його знову',
    // A file in the field, there and in a chat of a workspace: why it cannot go; what would make room for it on the host
    'rm.fl.big': '{size}, а можна до 50 МБ', 'rm.fl.empty': 'порожній файл', 'rm.fl.folder': 'папку надіслати не можна', 'rm.fl.fix': 'Приберіть файл, який не підходить',
    'rm.fl.many': 'Не більше {max} файлів', 'rm.fl.lost': 'не прочитався тут: виберіть його знову', 'rm.fl.heavy': 'Разом більше 100 МБ: надішліть частину окремо',
    'rm.fl.free': 'Видалити старі файли · {size}', 'rm.fl.noOld': 'старих файлів немає: видаліть непотрібну кімнату, найбільше займає «{room}» — {size}', 'rm.fl.gone': 'файл видалено',
  },
  es: {
    'rm.row.sending': 'tu mensaje se está enviando', 'rm.row.offline': 'tu mensaje espera la red', 'rm.row.refused': 'tu mensaje no se envió', 'rm.row.notSent': '{room}: tu mensaje no se envió. {why}',
    'rm.row.cut': 'La app se cerró antes de que saliera. Lo que escribiste está en el campo de la sala',
    'rm.r.lost_file': 'El archivo no se pudo leer en este dispositivo: elígelo de nuevo',
    // A file in the field, there and in a chat of a workspace: why it cannot go; what would make room for it on the host
    'rm.fl.big': '{size}, y se puede hasta 50 MB', 'rm.fl.empty': 'archivo vacío', 'rm.fl.folder': 'no se puede enviar una carpeta', 'rm.fl.fix': 'Quita el archivo que no sirve',
    'rm.fl.many': 'Como máximo {max} archivos', 'rm.fl.lost': 'no se pudo leer aquí: elígelo de nuevo', 'rm.fl.heavy': 'Juntos pasan de 100 MB: envía una parte aparte',
    'rm.fl.free': 'Eliminar archivos viejos · {size}', 'rm.fl.noOld': 'no hay archivos viejos: elimina una sala que no necesites, la que más ocupa es «{room}» — {size}', 'rm.fl.gone': 'archivo eliminado',
  },
});
