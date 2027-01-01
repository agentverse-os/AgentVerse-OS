import { defineMessages } from '../define';

// The set "Animals" — its name and the names of its twelve characters (bots.ts SETS.beast) — and the words of a character's own trick
// (`bots.trick.*`, bots.ts faceHint: "fox cub — wags its tail"; "Its own trick: …" under the portrait of the bot's form, `bots.trickOf`),
// for the animals and for the tiles, whose own move got a move of the whole face. And what the field of the avatar says of a bot whose
// avatar is of a set the service does not take (`bots.set.unknown`, BotAvatarField.svelte).
export default defineMessages({
  en: {
    'bots.set.beast': 'Animals',
    'bots.set.unknown': 'The service does not know this set — to save changes to the bot, pick another avatar.',
    'bots.face.btcat': 'kitten', 'bots.face.btdog': 'puppy', 'bots.face.btfox': 'fox cub', 'bots.face.btbunny': 'bunny', 'bots.face.btbear': 'bear cub', 'bots.face.btpanda': 'panda',
    'bots.face.btraccoon': 'raccoon', 'bots.face.btkoala': 'koala', 'bots.face.btlion': 'lion cub', 'bots.face.btfrog': 'frog', 'bots.face.btpenguin': 'penguin', 'bots.face.btowl': 'eagle owl',
    'bots.faceTrick': '{name} — {trick}', 'bots.trickOf': 'Its own trick: {trick}',
    'bots.trick.btcat': 'crouches and pounces', 'bots.trick.btdog': 'flaps its ears and sticks its tongue out', 'bots.trick.btfox': 'wags its tail', 'bots.trick.btbunny': 'drops its ears and hops',
    'bots.trick.btbear': 'yawns', 'bots.trick.btpanda': 'plays peekaboo', 'bots.trick.btraccoon': 'looks round slyly and winks', 'bots.trick.btkoala': 'flaps its ears',
    'bots.trick.btlion': 'roars, its mane on end', 'bots.trick.btfrog': 'puffs out its throat', 'bots.trick.btpenguin': 'waddles and flaps its flippers', 'bots.trick.btowl': 'turns its head',
    'bots.trick.pilot': 'hops and wiggles its antenna', 'bots.trick.owl': 'tilts its head and nods', 'bots.trick.cat': 'twitches an ear and shakes its head', 'bots.trick.eye': 'squints and looks around',
    'bots.trick.visor': 'hops, its lights run', 'bots.trick.bear': 'nods and wiggles its ears', 'bots.trick.fox': 'hops and tilts its head', 'bots.trick.ghost': 'floats up and fades',
  },
  ru: {
    'bots.set.beast': 'Животные',
    'bots.set.unknown': 'Этот набор сервис не знает — чтобы сохранить правки бота, выберите другой аватар.',
    'bots.face.btcat': 'котёнок', 'bots.face.btdog': 'щенок', 'bots.face.btfox': 'лисёнок', 'bots.face.btbunny': 'кролик', 'bots.face.btbear': 'медвежонок', 'bots.face.btpanda': 'панда',
    'bots.face.btraccoon': 'енот', 'bots.face.btkoala': 'коала', 'bots.face.btlion': 'львёнок', 'bots.face.btfrog': 'лягушка', 'bots.face.btpenguin': 'пингвин', 'bots.face.btowl': 'филин',
    'bots.faceTrick': '{name} — {trick}', 'bots.trickOf': 'Свой трюк: {trick}',
    'bots.trick.btcat': 'припадает и прыгает', 'bots.trick.btdog': 'хлопает ушами и высовывает язык', 'bots.trick.btfox': 'машет хвостом', 'bots.trick.btbunny': 'роняет уши и подпрыгивает',
    'bots.trick.btbear': 'зевает', 'bots.trick.btpanda': 'играет в «ку-ку»', 'bots.trick.btraccoon': 'хитро оглядывается и подмигивает', 'bots.trick.btkoala': 'хлопает ушами',
    'bots.trick.btlion': 'рычит, грива дыбом', 'bots.trick.btfrog': 'раздувает горло', 'bots.trick.btpenguin': 'ковыляет и машет крыльями', 'bots.trick.btowl': 'поворачивает голову',
    'bots.trick.pilot': 'подпрыгивает и качает антенной', 'bots.trick.owl': 'наклоняет голову и кивает', 'bots.trick.cat': 'дёргает ухом и мотает головой', 'bots.trick.eye': 'жмурится и смотрит по сторонам',
    'bots.trick.visor': 'подпрыгивает, огоньки бегут', 'bots.trick.bear': 'кивает и шевелит ушами', 'bots.trick.fox': 'подпрыгивает и наклоняет голову', 'bots.trick.ghost': 'взлетает и тает',
  },
  uk: {
    'bots.set.beast': 'Тварини',
    'bots.set.unknown': 'Цей набір сервіс не знає — щоб зберегти зміни бота, виберіть інший аватар.',
    'bots.face.btcat': 'кошеня', 'bots.face.btdog': 'цуценя', 'bots.face.btfox': 'лисеня', 'bots.face.btbunny': 'кролик', 'bots.face.btbear': 'ведмежа', 'bots.face.btpanda': 'панда',
    'bots.face.btraccoon': 'єнот', 'bots.face.btkoala': 'коала', 'bots.face.btlion': 'левеня', 'bots.face.btfrog': 'жабка', 'bots.face.btpenguin': 'пінгвін', 'bots.face.btowl': 'пугач',
    'bots.faceTrick': '{name} — {trick}', 'bots.trickOf': 'Власний трюк: {trick}',
    'bots.trick.btcat': 'припадає і стрибає', 'bots.trick.btdog': 'плескає вухами й висовує язика', 'bots.trick.btfox': 'махає хвостом', 'bots.trick.btbunny': 'опускає вуха й підстрибує',
    'bots.trick.btbear': 'позіхає', 'bots.trick.btpanda': 'грається в «ку-ку»', 'bots.trick.btraccoon': 'хитро озирається й підморгує', 'bots.trick.btkoala': 'плескає вухами',
    'bots.trick.btlion': 'гарчить, грива дибки', 'bots.trick.btfrog': 'роздуває горло', 'bots.trick.btpenguin': 'шкутильгає й махає крильцями', 'bots.trick.btowl': 'повертає голову',
    'bots.trick.pilot': 'підстрибує й хитає антеною', 'bots.trick.owl': 'нахиляє голову й киває', 'bots.trick.cat': 'смикає вухом і мотає головою', 'bots.trick.eye': 'мружиться й дивиться навсібіч',
    'bots.trick.visor': 'підстрибує, вогники біжать', 'bots.trick.bear': 'киває й ворушить вухами', 'bots.trick.fox': 'підстрибує й нахиляє голову', 'bots.trick.ghost': 'злітає й тане',
  },
  es: {
    'bots.set.beast': 'Animales',
    'bots.set.unknown': 'El servicio no conoce este conjunto: para guardar los cambios del bot, elige otro avatar.',
    'bots.face.btcat': 'gatito', 'bots.face.btdog': 'perrito', 'bots.face.btfox': 'zorrito', 'bots.face.btbunny': 'conejo', 'bots.face.btbear': 'osezno', 'bots.face.btpanda': 'panda',
    'bots.face.btraccoon': 'mapache', 'bots.face.btkoala': 'koala', 'bots.face.btlion': 'leoncito', 'bots.face.btfrog': 'rana', 'bots.face.btpenguin': 'pingüino', 'bots.face.btowl': 'búho real',
    'bots.faceTrick': '{name} — {trick}', 'bots.trickOf': 'Su truco: {trick}',
    'bots.trick.btcat': 'se agazapa y salta', 'bots.trick.btdog': 'agita las orejas y saca la lengua', 'bots.trick.btfox': 'mueve la cola', 'bots.trick.btbunny': 'deja caer las orejas y da un brinco',
    'bots.trick.btbear': 'bosteza', 'bots.trick.btpanda': 'juega al cucú', 'bots.trick.btraccoon': 'mira de reojo y guiña un ojo', 'bots.trick.btkoala': 'agita las orejas',
    'bots.trick.btlion': 'ruge con la melena erizada', 'bots.trick.btfrog': 'infla la garganta', 'bots.trick.btpenguin': 'se bambolea y agita las aletas', 'bots.trick.btowl': 'gira la cabeza',
    'bots.trick.pilot': 'brinca y mueve la antena', 'bots.trick.owl': 'ladea la cabeza y asiente', 'bots.trick.cat': 'mueve una oreja y sacude la cabeza', 'bots.trick.eye': 'entorna los ojos y mira alrededor',
    'bots.trick.visor': 'brinca y sus luces corren', 'bots.trick.bear': 'asiente y mueve las orejas', 'bots.trick.fox': 'brinca y ladea la cabeza', 'bots.trick.ghost': 'se eleva y se desvanece',
  },
});
