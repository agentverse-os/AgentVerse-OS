import { defineMessages } from '../define';

// The bot form (BotForm.svelte, BotAvatarField.svelte, sections/Bots.svelte): the three cards and the headings inside "How it works",
// the line that leads to the personality in "Memory", the field of the avatar (the character's name and what it is, the sets with how
// many characters), the mark of what is not saved yet (the tab "Settings", the panel's title, "＋" of a new bot), the page of a new bot
// (its workspace stopped since), what a worker of the list is doing (waiting for the owner). The words of the fields themselves are the
// form's of before (`bots.f.*`, bots.ts).
export default defineMessages({
  en: {
    'bf.card.who': 'Who it is', 'bf.card.how': 'How it works', 'bf.card.engine': 'Engine and sign-in',
    'bf.sub.workers': 'Workers', 'bf.sub.limits': 'Limits',
    'bf.soulLink': 'Personality — in «Memory»', 'bf.soulHint': 'SOUL.md — who it is and how it works; later edited in «Memory»',
    'bf.av.none': 'No avatar yet', 'bf.av.noneHint': 'Pick a character or put your own picture.',
    'bf.av.own': 'Your own picture', 'bf.av.ownHint': 'A picture from your device.',
    'bf.av.setN.one': '{set}: {n} character', 'bf.av.setN.few': '{set}: {n} characters', 'bf.av.setN.many': '{set}: {n} characters', 'bf.av.setN.other': '{set}: {n} characters',
    'bf.unsaved': 'unsaved changes', 'bf.unsavedTab': '{view}, unsaved changes', 'bf.newDraft': 'Create a bot — a draft is waiting',
    'bf.wsStopped': 'The workspace «{ws}» is not running — pick a running one', 'bf.wsMoved': 'The workspace «{was}» has stopped — the bot goes to «{ws}»',
    'bf.does.ask': 'waits for you: {what}',
  },
  ru: {
    'bf.card.who': 'Кто он', 'bf.card.how': 'Как работает', 'bf.card.engine': 'Движок и вход',
    'bf.sub.workers': 'Исполнители', 'bf.sub.limits': 'Пределы',
    'bf.soulLink': 'Личность — в «Памяти»', 'bf.soulHint': 'SOUL.md — кто он и как работает; потом правится в «Памяти»',
    'bf.av.none': 'Аватар не выбран', 'bf.av.noneHint': 'Выберите персонажа или поставьте свой рисунок.',
    'bf.av.own': 'Свой рисунок', 'bf.av.ownHint': 'Картинка с устройства.',
    'bf.av.setN.one': '{set}: {n} персонаж', 'bf.av.setN.few': '{set}: {n} персонажа', 'bf.av.setN.many': '{set}: {n} персонажей', 'bf.av.setN.other': '{set}: {n} персонажа',
    'bf.unsaved': 'есть несохранённые правки', 'bf.unsavedTab': '{view}, есть несохранённые правки', 'bf.newDraft': 'Создать бота — есть начатый черновик',
    'bf.wsStopped': 'Рабочее место «{ws}» не запущено — выберите запущенное', 'bf.wsMoved': 'Рабочее место «{was}» остановлено — бот встанет в «{ws}»',
    'bf.does.ask': 'ждёт вас: {what}',
  },
  uk: {
    'bf.card.who': 'Хто він', 'bf.card.how': 'Як працює', 'bf.card.engine': 'Рушій і вхід',
    'bf.sub.workers': 'Виконавці', 'bf.sub.limits': 'Межі',
    'bf.soulLink': 'Особистість — у «Пам’яті»', 'bf.soulHint': 'SOUL.md — хто він і як працює; потім редагується в «Пам’яті»',
    'bf.av.none': 'Аватар не вибрано', 'bf.av.noneHint': 'Виберіть персонажа або поставте свій малюнок.',
    'bf.av.own': 'Власний малюнок', 'bf.av.ownHint': 'Зображення з пристрою.',
    'bf.av.setN.one': '{set}: {n} персонаж', 'bf.av.setN.few': '{set}: {n} персонажі', 'bf.av.setN.many': '{set}: {n} персонажів', 'bf.av.setN.other': '{set}: {n} персонажа',
    'bf.unsaved': 'є незбережені правки', 'bf.unsavedTab': '{view}, є незбережені правки', 'bf.newDraft': 'Створити бота — є розпочата чернетка',
    'bf.wsStopped': 'Робоче місце «{ws}» не запущено — виберіть запущене', 'bf.wsMoved': 'Робоче місце «{was}» зупинено — бот стане в «{ws}»',
    'bf.does.ask': 'чекає на вас: {what}',
  },
  es: {
    'bf.card.who': 'Quién es', 'bf.card.how': 'Cómo trabaja', 'bf.card.engine': 'Motor y acceso',
    'bf.sub.workers': 'Ejecutores', 'bf.sub.limits': 'Límites',
    'bf.soulLink': 'Personalidad — en «Memoria»', 'bf.soulHint': 'SOUL.md — quién es y cómo trabaja; luego se edita en «Memoria»',
    'bf.av.none': 'Sin avatar todavía', 'bf.av.noneHint': 'Elige un personaje o pon tu propia imagen.',
    'bf.av.own': 'Imagen propia', 'bf.av.ownHint': 'Una imagen de tu dispositivo.',
    'bf.av.setN.one': '{set}: {n} personaje', 'bf.av.setN.few': '{set}: {n} personajes', 'bf.av.setN.many': '{set}: {n} personajes', 'bf.av.setN.other': '{set}: {n} personajes',
    'bf.unsaved': 'hay cambios sin guardar', 'bf.unsavedTab': '{view}, hay cambios sin guardar', 'bf.newDraft': 'Crear un bot — hay un borrador empezado',
    'bf.wsStopped': 'El espacio de trabajo «{ws}» no está en marcha: elige uno en marcha', 'bf.wsMoved': 'El espacio de trabajo «{was}» se ha detenido: el bot irá a «{ws}»',
    'bf.does.ask': 'te espera: {what}',
  },
});
