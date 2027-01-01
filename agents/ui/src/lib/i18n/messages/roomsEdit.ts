import { defineMessages } from '../define';

// The part "Room" of the rooms: what the main chunk says of it — the source `rooms` of "What the bot reads" (BotSide.svelte): the owner's instructions for all
// bots of a room, an item for each room the bot is in that has them. The words of the room itself come with it: i18n/lazy/roomsEdit.ts.
export default defineMessages({
  en: {
    'bp.src.rooms': 'Instructions in rooms', 'bp.say.rooms': 'What you have written in “Instructions for all” of the rooms this bot is in. It reads them when it answers in that room.',
    'bp.sum.rooms.one': '{n} room', 'bp.sum.rooms.few': '{n} rooms', 'bp.sum.rooms.many': '{n} rooms', 'bp.sum.rooms.other': '{n} rooms',
  },
  ru: {
    'bp.src.rooms': 'Указания в комнатах', 'bp.say.rooms': 'Что вы написали в «Указаниях всем» комнат, где есть этот бот. Он читает их, когда отвечает в той комнате.',
    'bp.sum.rooms.one': '{n} комната', 'bp.sum.rooms.few': '{n} комнаты', 'bp.sum.rooms.many': '{n} комнат', 'bp.sum.rooms.other': '{n} комнаты',
  },
  uk: {
    'bp.src.rooms': 'Вказівки в кімнатах', 'bp.say.rooms': 'Що ви написали у «Вказівках всім» кімнат, де є цей бот. Він читає їх, коли відповідає в тій кімнаті.',
    'bp.sum.rooms.one': '{n} кімната', 'bp.sum.rooms.few': '{n} кімнати', 'bp.sum.rooms.many': '{n} кімнат', 'bp.sum.rooms.other': '{n} кімнати',
  },
  es: {
    'bp.src.rooms': 'Instrucciones en las salas', 'bp.say.rooms': 'Lo que escribiste en «Instrucciones para todos» de las salas donde está este bot. Las lee cuando responde en esa sala.',
    'bp.sum.rooms.one': '{n} sala', 'bp.sum.rooms.few': '{n} salas', 'bp.sum.rooms.many': '{n} salas', 'bp.sum.rooms.other': '{n} salas',
  },
});
