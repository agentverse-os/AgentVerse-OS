import { defineMessages } from '../define';

// The "Mode and effort" form (ModePanel.svelte): what the form adds to the strings it shares with the composer — the names
// of its sections, the word of the reset link, and a note for each value of the prompt cache and for the standard service
// tier: a note stands under the control and speaks only of the value chosen. Names of effort steps and of cache values are
// not here: they are the CLI's own and are not translated.
export default defineMessages({
  en: {
    'mp.mode': 'Mode', 'mp.speed': 'Speed', 'mp.reset': 'reset',
    'mp.cacheAuto': 'as the CLI decides: 1 hour with a subscription, 5 minutes with a key and through the gate',
    'mp.cache5m': 'the cache lives 5 minutes: writing it is cheaper (1.25×); pays off when turns follow one another',
    'mp.cache1h': 'the cache lives 1 hour: writing it costs more (2× instead of 1.25×), reading costs the same; pays off with pauses longer than 5 minutes',
    'mp.tierStandard': 'standard', 'mp.tierStandardHint': 'no speed-up: the usual speed and usage',
    'mp.noModes': 'this engine has no modes to choose from',
  },
  ru: {
    'mp.mode': 'Режим', 'mp.speed': 'Скорость', 'mp.reset': 'сбросить',
    'mp.cacheAuto': 'как решит CLI: с подпиской — 1 час, с ключом и через gate — 5 минут',
    'mp.cache5m': 'кэш живёт 5 минут: запись дешевле (1.25×); выгодно, когда ходы идут подряд',
    'mp.cache1h': 'кэш живёт 1 час: запись дороже (2× вместо 1.25×), чтение то же; выгодно при паузах дольше 5 минут',
    'mp.tierStandard': 'обычная', 'mp.tierStandardHint': 'без ускорения: обычная скорость и расход',
    'mp.noModes': 'у этого движка нет режимов на выбор',
  },
  uk: {
    'mp.mode': 'Режим', 'mp.speed': 'Швидкість', 'mp.reset': 'скинути',
    'mp.cacheAuto': 'як вирішить CLI: з підпискою — 1 година, з ключем і через gate — 5 хвилин',
    'mp.cache5m': 'кеш живе 5 хвилин: запис дешевший (1.25×); вигідно, коли ходи йдуть поспіль',
    'mp.cache1h': 'кеш живе 1 годину: запис дорожчий (2× замість 1.25×), читання те саме; вигідно за пауз, довших за 5 хвилин',
    'mp.tierStandard': 'звичайна', 'mp.tierStandardHint': 'без прискорення: звичайна швидкість і витрата',
    'mp.noModes': 'у цього рушія немає режимів на вибір',
  },
  es: {
    'mp.mode': 'Modo', 'mp.speed': 'Velocidad', 'mp.reset': 'restablecer',
    'mp.cacheAuto': 'como decida la CLI: 1 hora con suscripción, 5 minutos con clave y a través del gate',
    'mp.cache5m': 'la caché dura 5 minutos: escribirla cuesta menos (1.25×); conviene cuando los turnos van seguidos',
    'mp.cache1h': 'la caché dura 1 hora: escribirla cuesta más (2× en lugar de 1.25×), leerla cuesta lo mismo; conviene con pausas de más de 5 minutos',
    'mp.tierStandard': 'normal', 'mp.tierStandardHint': 'sin aceleración: velocidad y consumo habituales',
    'mp.noModes': 'este motor no tiene modos para elegir',
  },
});
