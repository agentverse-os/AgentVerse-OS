import { defineMessages } from '../define';

// The files an answer of an agent names (Answer.svelte, AnswerFiles.svelte, answerLook.svelte.ts): the menu of a name and of a tile, a size, what is said when a
// file or its workspace does not come. The words of the tiles are those of the rooms (i18n/lazy/roomsFiles.ts), which come with the rooms alone.
export default defineMessages({
  en: {
    'af.show': 'Show in “Files”', 'af.copy': 'Copy path', 'af.copied': 'Path copied',
    'af.get': 'Download {name}', 'af.open': 'Open {name}', 'af.showName': 'Show {name} in “Files”', 'af.more': 'What to do with {name}', 'af.rest': '{n} more',
    'af.look': 'Open', 'af.none': 'There is no such file in the workspace', 'af.stuck': 'The folder of this file does not answer', 'af.gone': 'The file is not there any more: it was deleted or moved', 'af.goneShort': 'the file is deleted', 'af.noneHere': '{name} is not here any more',
    'af.big': '{size}: over 64 MB, cannot be downloaded from here', 'af.over': 'over 64 MB',
    'af.down': 'The workspace is stopped', 'af.silent': 'The workspace does not answer',
    'af.b': '{n} B', 'af.kb': '{n} KB', 'af.mb': '{n} MB', 'af.gb': '{n} GB',
  },
  ru: {
    'af.show': 'Показать в «Файлах»', 'af.copy': 'Скопировать путь', 'af.copied': 'Путь скопирован',
    'af.get': 'Скачать {name}', 'af.open': 'Открыть {name}', 'af.showName': 'Показать {name} в «Файлах»', 'af.more': 'Что сделать с {name}', 'af.rest': 'ещё {n}',
    'af.look': 'Открыть', 'af.none': 'Такого файла в рабочем месте нет', 'af.stuck': 'Папка этого файла не отвечает', 'af.gone': 'Файла больше нет: его удалили или перенесли', 'af.goneShort': 'файл удалён', 'af.noneHere': '{name} здесь больше нет',
    'af.big': '{size}: больше 64 МБ, отсюда не скачать', 'af.over': 'больше 64 МБ',
    'af.down': 'Рабочее место остановлено', 'af.silent': 'Рабочее место не отвечает',
    'af.b': '{n} Б', 'af.kb': '{n} КБ', 'af.mb': '{n} МБ', 'af.gb': '{n} ГБ',
  },
  uk: {
    'af.show': 'Показати у «Файлах»', 'af.copy': 'Скопіювати шлях', 'af.copied': 'Шлях скопійовано',
    'af.get': 'Завантажити {name}', 'af.open': 'Відкрити {name}', 'af.showName': 'Показати {name} у «Файлах»', 'af.more': 'Що зробити з {name}', 'af.rest': 'ще {n}',
    'af.look': 'Відкрити', 'af.none': 'Такого файлу в робочому місці немає', 'af.stuck': 'Папка цього файлу не відповідає', 'af.gone': 'Файлу більше немає: його видалили або перенесли', 'af.goneShort': 'файл видалено', 'af.noneHere': '{name} тут більше немає',
    'af.big': '{size}: більше за 64 МБ, звідси не завантажити', 'af.over': 'більше за 64 МБ',
    'af.down': 'Робоче місце зупинено', 'af.silent': 'Робоче місце не відповідає',
    'af.b': '{n} Б', 'af.kb': '{n} КБ', 'af.mb': '{n} МБ', 'af.gb': '{n} ГБ',
  },
  es: {
    'af.show': 'Mostrar en «Archivos»', 'af.copy': 'Copiar la ruta', 'af.copied': 'Ruta copiada',
    'af.get': 'Descargar {name}', 'af.open': 'Abrir {name}', 'af.showName': 'Mostrar {name} en «Archivos»', 'af.more': 'Qué hacer con {name}', 'af.rest': '{n} más',
    'af.look': 'Abrir', 'af.none': 'No existe ese archivo en el espacio de trabajo', 'af.stuck': 'La carpeta de este archivo no responde', 'af.gone': 'El archivo ya no está: lo eliminaron o lo movieron', 'af.goneShort': 'archivo eliminado', 'af.noneHere': '{name} ya no está aquí',
    'af.big': '{size}: más de 64 MB, no se puede descargar desde aquí', 'af.over': 'más de 64 MB',
    'af.down': 'El espacio de trabajo está detenido', 'af.silent': 'El espacio de trabajo no responde',
    'af.b': '{n} B', 'af.kb': '{n} KB', 'af.mb': '{n} MB', 'af.gb': '{n} GB',
  },
});
