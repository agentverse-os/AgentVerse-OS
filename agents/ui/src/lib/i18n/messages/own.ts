// Words of the app's own parts: the read-aloud and the dictation (voice.svelte.ts), a file that is not read on the device (uploads.ts), the store of
// what is not sent yet (outbox.ts), a new service worker's notes.
import { defineMessages } from '../define';
export default defineMessages({
  en: {
    'own.reading': 'Reading the reply aloud', 'own.code': '(code)', 'own.stream.silent': 'dictation: the service gave no answer', 'own.stream.broke': 'the dictation broke off', 'own.stream.noopen': 'dictation: the connection did not open',
    'own.stream.closed': 'dictation: the connection is closed', 'own.stream.noend': 'the dictation brought no result', 'own.lostFile': 'The file could not be read on this device: choose it again', 'own.notReady': 'The server cannot do this yet. Reload the page',
    'own.noStore': 'IndexedDB is unavailable',
  },
  ru: {
    'own.reading': 'Читаю ответ', 'own.code': '(код)', 'own.stream.silent': 'поток: сервис не ответил', 'own.stream.broke': 'поток оборвался', 'own.stream.noopen': 'поток: соединение не открылось',
    'own.stream.closed': 'поток: соединение закрыто', 'own.stream.noend': 'поток не прислал итог', 'own.lostFile': 'Файл не прочитался на этом устройстве: выберите его снова', 'own.notReady': 'Сервер этого ещё не умеет. Обновите страницу',
    'own.noStore': 'IndexedDB недоступна',
  },
  uk: {
    'own.reading': 'Читаю відповідь', 'own.code': '(код)', 'own.stream.silent': 'диктування: сервіс не відповів', 'own.stream.broke': 'диктування обірвалося', 'own.stream.noopen': 'диктування: з’єднання не відкрилося',
    'own.stream.closed': 'диктування: з’єднання закрито', 'own.stream.noend': 'диктування не дало підсумку', 'own.lostFile': 'Файл не прочитався на цьому пристрої: виберіть його знову', 'own.notReady': 'Сервер цього ще не вміє. Оновіть сторінку',
    'own.noStore': 'IndexedDB недоступна',
  },
  es: {
    'own.reading': 'Leyendo la respuesta', 'own.code': '(código)', 'own.stream.silent': 'dictado: el servicio no respondió', 'own.stream.broke': 'el dictado se interrumpió', 'own.stream.noopen': 'dictado: la conexión no se abrió',
    'own.stream.closed': 'dictado: la conexión está cerrada', 'own.stream.noend': 'el dictado no dio ningún resultado', 'own.lostFile': 'El archivo no se pudo leer en este dispositivo: elígelo de nuevo', 'own.notReady': 'El servidor aún no sabe hacer esto. Recarga la página',
    'own.noStore': 'IndexedDB no está disponible',
  },
});
