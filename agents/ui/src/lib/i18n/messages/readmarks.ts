import { defineMessages } from '../define';

// What the owner has read, on all his devices alike (readMarks.svelte.ts, Unseen.svelte): the numbers of the lists, the line in a chat, the menus, a request answered on another device.
export default defineMessages({
  en: {
    'rd.n.one': '{n} new answer', 'rd.n.few': '{n} new answers', 'rd.n.many': '{n} new answers', 'rd.n.other': '{n} new answers',
    'rd.chats.one': 'something new in {n} chat', 'rd.chats.few': 'something new in {n} chats', 'rd.chats.many': 'something new in {n} chats', 'rd.chats.other': 'something new in {n} chats',
    'rd.filter': 'new', 'rd.all': 'Mark all read', 'rd.read': 'Mark as read', 'rd.unread': 'Mark as unread', 'rd.failed': 'Not marked: {why}',
    'rd.line': 'New since {when}', 'rd.up': 'Go to new since {when}', 'rd.upFar': 'Go to new',
    'rd.allowed': 'Allowed on another device', 'rd.denied': 'Denied on another device', 'rd.answered': 'Answered on another device',
  },
  ru: {
    'rd.n.one': '{n} новый ответ', 'rd.n.few': '{n} новых ответа', 'rd.n.many': '{n} новых ответов', 'rd.n.other': '{n} нового ответа',
    'rd.chats.one': 'новое в {n} чате', 'rd.chats.few': 'новое в {n} чатах', 'rd.chats.many': 'новое в {n} чатах', 'rd.chats.other': 'новое в {n} чата',
    'rd.filter': 'новые', 'rd.all': 'Прочитать всё', 'rd.read': 'Прочитано', 'rd.unread': 'Отметить непрочитанным', 'rd.failed': 'Отметка не поставлена: {why}',
    'rd.line': 'Новое с {when}', 'rd.up': 'К новому с {when}', 'rd.upFar': 'К новому',
    'rd.allowed': 'Разрешено на другом устройстве', 'rd.denied': 'Отклонено на другом устройстве', 'rd.answered': 'Отвечено на другом устройстве',
  },
  uk: {
    'rd.n.one': '{n} нова відповідь', 'rd.n.few': '{n} нові відповіді', 'rd.n.many': '{n} нових відповідей', 'rd.n.other': '{n} нової відповіді',
    'rd.chats.one': 'нове в {n} чаті', 'rd.chats.few': 'нове в {n} чатах', 'rd.chats.many': 'нове в {n} чатах', 'rd.chats.other': 'нове в {n} чату',
    'rd.filter': 'нові', 'rd.all': 'Прочитати все', 'rd.read': 'Прочитано', 'rd.unread': 'Позначити непрочитаним', 'rd.failed': 'Позначку не поставлено: {why}',
    'rd.line': 'Нове з {when}', 'rd.up': 'До нового з {when}', 'rd.upFar': 'До нового',
    'rd.allowed': 'Дозволено на іншому пристрої', 'rd.denied': 'Відхилено на іншому пристрої', 'rd.answered': 'Відповідь дано на іншому пристрої',
  },
  es: {
    'rd.n.one': '{n} respuesta nueva', 'rd.n.few': '{n} respuestas nuevas', 'rd.n.many': '{n} respuestas nuevas', 'rd.n.other': '{n} respuestas nuevas',
    'rd.chats.one': 'novedades en {n} chat', 'rd.chats.few': 'novedades en {n} chats', 'rd.chats.many': 'novedades en {n} chats', 'rd.chats.other': 'novedades en {n} chats',
    'rd.filter': 'nuevos', 'rd.all': 'Marcar todo leído', 'rd.read': 'Marcar como leído', 'rd.unread': 'Marcar como no leído', 'rd.failed': 'No se ha marcado: {why}',
    'rd.line': 'Nuevo desde {when}', 'rd.up': 'Ir a lo nuevo desde {when}', 'rd.upFar': 'Ir a lo nuevo',
    'rd.allowed': 'Permitido en otro dispositivo', 'rd.denied': 'Rechazado en otro dispositivo', 'rd.answered': 'Respondido en otro dispositivo',
  },
});
