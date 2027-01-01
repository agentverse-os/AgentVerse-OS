import { defineMessages } from '../define';

// The part "Schedule" of the rooms: what the main chunk says of it — the line of the section "Jobs" that leads to the rooms with a schedule
// (sections/Routines.svelte; the names of the rooms stand behind it, each a press) —, and the head of a turn a bot's own job has brought, in "What the bot read
// and did" (Chat.svelte). Where a job a bot has set in a room runs — `rm.taskAt` of rooms.ts. The words of the schedule itself come with the room:
// i18n/lazy/roomsJobs.ts.
export default defineMessages({
  en: { 'rm.tab.jobs': 'Rooms have a schedule too:', 'rm.tab.open': 'Open the schedule of the room “{room}”', 'rm.ev.clock': 'From the room: by the schedule' },
  ru: { 'rm.tab.jobs': 'Расписание есть и в комнатах:', 'rm.tab.open': 'Открыть расписание комнаты «{room}»', 'rm.ev.clock': 'Из комнаты: по расписанию' },
  uk: { 'rm.tab.jobs': 'Розклад є і в кімнатах:', 'rm.tab.open': 'Відкрити розклад кімнати «{room}»', 'rm.ev.clock': 'З кімнати: за розкладом' },
  es: { 'rm.tab.jobs': 'También hay horario en las salas:', 'rm.tab.open': 'Abrir el horario de la sala «{room}»', 'rm.ev.clock': 'De la sala: por horario' },
});
