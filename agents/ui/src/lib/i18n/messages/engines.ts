import { defineMessages } from '../define';

// A retired engine (agentd engines.rs `RETIRED`): the line in place of the composer of its old conversation, its mark in
// the bot's list of conversations, the note on an agent of the "Agents" section left on it
export default defineMessages({
  en: {
    'eng.retired': 'The {name} engine has been retired: this conversation can be read and exported, but not continued. Start a new conversation on another engine.',
    'eng.retiredShort': '{name} · retired',
    'rt.retired': 'The {name} engine has been retired: this agent\'s runs are skipped. Pick another engine and save.',
  },
  ru: {
    'eng.retired': 'Движок {name} снят: беседу можно читать и выгрузить, продолжить нельзя. Начните новую беседу на другом движке.',
    'eng.retiredShort': '{name} · снят',
    'rt.retired': 'Движок {name} снят: запуски этого агента пропускаются. Выберите другой движок и сохраните.',
  },
  uk: {
    'eng.retired': 'Рушій {name} знято: бесіду можна читати й вивантажити, продовжити не можна. Почніть нову бесіду на іншому рушії.',
    'eng.retiredShort': '{name} · знято',
    'rt.retired': 'Рушій {name} знято: запуски цього агента пропускаються. Виберіть інший рушій і збережіть.',
  },
  es: {
    'eng.retired': 'El motor {name} se ha retirado: la conversación se puede leer y exportar, pero no continuar. Empieza una conversación nueva con otro motor.',
    'eng.retiredShort': '{name} · retirado',
    'rt.retired': 'El motor {name} se ha retirado: las ejecuciones de este agente se omiten. Elige otro motor y guarda.',
  },
});
