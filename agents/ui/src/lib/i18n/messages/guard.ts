import { defineMessages } from '../define';

// A workspace is not trusted: a request whose address an id would bend is not sent (api.ts guardUrl); a picture from
// another site in an agent's message is not loaded, a link opens it in a new tab (Md.svelte).
export default defineMessages({
  en: {
    'api.badPath': 'The request was not sent: its address contains an id that is not allowed',
    'md.remoteImage': 'Image from another site · {host}',
  },
  ru: {
    'api.badPath': 'Запрос не отправлен: в его адресе недопустимый идентификатор',
    'md.remoteImage': 'Картинка с другого сайта · {host}',
  },
  uk: {
    'api.badPath': 'Запит не надіслано: в його адресі недопустимий ідентифікатор',
    'md.remoteImage': 'Картинка з іншого сайту · {host}',
  },
  es: {
    'api.badPath': 'La solicitud no se envió: su dirección contiene un identificador no permitido',
    'md.remoteImage': 'Imagen de otro sitio · {host}',
  },
});
