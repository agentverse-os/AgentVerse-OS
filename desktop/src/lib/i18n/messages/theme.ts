// Names of background presets, ready-made themes and the colour schemes shared with "Agents" (theme.ts and schemes.ts store
// the keys, Settings show t(key)).
import { defineMessages } from '../define';
export default defineMessages({
  en: {
    'theme.bg.none': 'No wallpaper', 'theme.bg.black': 'Black', 'theme.bg.monolith': 'Monolith', 'theme.bg.monolithLockup': 'Monolith · logo', 'theme.bg.monolithQuiet': 'Monolith · quiet',
    'theme.bg.umbrelSunset': 'Umbrel · sunset', 'theme.bg.umbrelDusk': 'Umbrel · tropical dusk', 'theme.bg.umbrelDunes': 'Umbrel · dunes', 'theme.bg.umbrelAurora': 'Umbrel · aurora',
    'theme.bg.nebula': 'Nebula', 'theme.bg.dusk': 'Dusk', 'theme.bg.forest': 'Forest', 'theme.bg.graphite': 'Graphite', 'theme.bg.retroTeal': 'Retro · teal', 'theme.bg.custom': 'Custom image (URL)',
    'theme.t.monolith': 'Monolith', 'theme.t.monolith.hint': 'signature: glass, blue-violet accent, space',
    'theme.t.umbrel': 'Umbrel', 'theme.t.umbrel.hint': 'like umbrelOS 2: dock, app grid, dark glass over a landscape, accent from the wallpaper',
    'theme.t.glassDark': 'Glass · dark', 'theme.t.glassDark.hint': 'translucent panels with strong blur and highlights',
    'theme.t.glassLight': 'Glass · light', 'theme.t.glassLight.hint': 'the same glass on a light background',
    'theme.t.classic': 'Nebula', 'theme.t.classic.hint': 'flat panels, teal accent, nebula',
    'theme.t.oled': 'OLED · black', 'theme.t.oled.hint': 'pure black without transparency, saves battery',
    'theme.t.contrastDark': 'High contrast · dark', 'theme.t.contrastDark.hint': 'opaque panels, yellow accent, larger text',
    'theme.t.contrastLight': 'High contrast · light', 'theme.t.contrastLight.hint': 'black text on white, navy accent', 'theme.t.retro': 'Retro 95', 'theme.t.retro.hint': 'for fun: grey panels with hard bevels, a navy title bar, a teal desktop',
    // the colour schemes shared with "Agents": the same words as there (agents/ui/src/lib/i18n/messages/appearance.ts,
    // look.*); scripts/schemes-check.mjs compares them
    'theme.scheme': 'Color scheme', 'theme.schemeHint': 'Each scheme includes background, text and accent colors for both light and dark modes.', 'theme.chooseScheme': 'Choose {name}', 'theme.accent.scheme': 'From scheme', 'theme.accent.blue': 'Blue', 'theme.accent.violet': 'Violet', 'theme.accent.green': 'Green', 'theme.accent.orange': 'Orange', 'theme.s.retro': 'Retro 95', 'theme.s.crt': 'Retro Terminal', 'theme.s.classic.hint': 'The familiar app colors.', 'theme.s.graphite.hint': 'Neutral gray with a restrained accent.', 'theme.s.nord.hint': 'Cool blue and soft northern tones.', 'theme.s.dracula.hint': 'Purple and pink highlights.', 'theme.s.monokai.hint': 'Warm gray with vivid green.', 'theme.s.solarized.hint': 'Warm backgrounds and balanced blue.', 'theme.s.contrast.hint': 'Clear outlines and stronger contrast.', 'theme.s.matrix.hint': 'Deep green backgrounds and glowing green accents.', 'theme.s.cyber.hint': 'Violet and navy with neon yellow, pink and cyan.', 'theme.s.retro.hint': 'Mid-90s grey panels: hard bevels, square corners, a navy title bar.', 'theme.s.crt.hint': 'An 80s phosphor terminal: monospace, line frames; light mode is paper.',
  },
  ru: {
    'theme.bg.none': 'Без фона', 'theme.bg.black': 'Чёрный', 'theme.bg.monolith': 'Monolith', 'theme.bg.monolithLockup': 'Monolith · логотип', 'theme.bg.monolithQuiet': 'Monolith · тихий',
    'theme.bg.umbrelSunset': 'Umbrel · закат', 'theme.bg.umbrelDusk': 'Umbrel · тропические сумерки', 'theme.bg.umbrelDunes': 'Umbrel · дюны', 'theme.bg.umbrelAurora': 'Umbrel · сияние',
    'theme.bg.nebula': 'Туманность', 'theme.bg.dusk': 'Сумерки', 'theme.bg.forest': 'Лес', 'theme.bg.graphite': 'Графит', 'theme.bg.retroTeal': 'Ретро · бирюза', 'theme.bg.custom': 'Своё изображение (URL)',
    'theme.t.monolith': 'Monolith', 'theme.t.monolith.hint': 'фирменная: стекло, сине-фиолетовый акцент, космос',
    'theme.t.umbrel': 'Umbrel', 'theme.t.umbrel.hint': 'как umbrelOS 2: док, сетка приложений, тёмное стекло поверх пейзажа, акцент от обоев',
    'theme.t.glassDark': 'Стекло · тёмная', 'theme.t.glassDark.hint': 'прозрачные панели с сильным размытием и бликами',
    'theme.t.glassLight': 'Стекло · светлая', 'theme.t.glassLight.hint': 'то же стекло на светлом фоне',
    'theme.t.classic': 'Туманность', 'theme.t.classic.hint': 'плоские панели, бирюзовый акцент, туманность',
    'theme.t.oled': 'OLED · чёрный', 'theme.t.oled.hint': 'чистый чёрный без прозрачности, экономит батарею',
    'theme.t.contrastDark': 'Высокий контраст · тёмная', 'theme.t.contrastDark.hint': 'непрозрачные панели, жёлтый акцент, крупнее текст',
    'theme.t.contrastLight': 'Высокий контраст · светлая', 'theme.t.contrastLight.hint': 'чёрный текст на белом, тёмно-синий акцент', 'theme.t.retro': 'Ретро 95', 'theme.t.retro.hint': 'для забавы: серые панели с жёсткими фасками, синий заголовок окна, бирюзовый стол',
    // the colour schemes shared with "Agents": the same words as there (agents/ui/src/lib/i18n/messages/appearance.ts,
    // look.*); scripts/schemes-check.mjs compares them
    'theme.scheme': 'Цветовая схема', 'theme.schemeHint': 'Каждая схема включает цвета фона, текста и акцента для светлого и тёмного режимов.', 'theme.chooseScheme': 'Выбрать {name}', 'theme.accent.scheme': 'Из схемы', 'theme.accent.blue': 'Синий', 'theme.accent.violet': 'Фиолетовый', 'theme.accent.green': 'Зелёный', 'theme.accent.orange': 'Оранжевый', 'theme.s.retro': 'Ретро 95', 'theme.s.crt': 'Ретро-терминал', 'theme.s.classic.hint': 'Привычные цвета приложения.', 'theme.s.graphite.hint': 'Нейтральные серые тона и сдержанный акцент.', 'theme.s.nord.hint': 'Холодный синий и мягкие северные тона.', 'theme.s.dracula.hint': 'Фиолетовые и розовые акценты.', 'theme.s.monokai.hint': 'Тёплый серый и яркий зелёный.', 'theme.s.solarized.hint': 'Тёплый фон и спокойный синий.', 'theme.s.contrast.hint': 'Чёткие границы и повышенный контраст.', 'theme.s.matrix.hint': 'Глубокие зелёные фоны и неоновые зелёные акценты.', 'theme.s.cyber.hint': 'Фиолетовый и тёмно-синий с неоновым жёлтым, розовым и бирюзовым.', 'theme.s.retro.hint': 'Серые панели середины 90-х: жёсткие фаски, прямые углы, тёмно-синий заголовок.', 'theme.s.crt.hint': 'Люминофорный терминал 80-х: моноширинный шрифт, рамки линиями; светлая — бумага.',
  },
  uk: {
    'theme.bg.none': 'Без тла', 'theme.bg.black': 'Чорний', 'theme.bg.monolith': 'Monolith', 'theme.bg.monolithLockup': 'Monolith · логотип', 'theme.bg.monolithQuiet': 'Monolith · тихий',
    'theme.bg.umbrelSunset': 'Umbrel · захід', 'theme.bg.umbrelDusk': 'Umbrel · тропічні сутінки', 'theme.bg.umbrelDunes': 'Umbrel · дюни', 'theme.bg.umbrelAurora': 'Umbrel · сяйво',
    'theme.bg.nebula': 'Туманність', 'theme.bg.dusk': 'Сутінки', 'theme.bg.forest': 'Ліс', 'theme.bg.graphite': 'Графіт', 'theme.bg.retroTeal': 'Ретро · бірюза', 'theme.bg.custom': 'Власне зображення (URL)',
    'theme.t.monolith': 'Monolith', 'theme.t.monolith.hint': 'фірмова: скло, синьо-фіолетовий акцент, космос',
    'theme.t.umbrel': 'Umbrel', 'theme.t.umbrel.hint': 'як umbrelOS 2: док, сітка застосунків, темне скло поверх пейзажу, акцент від шпалер',
    'theme.t.glassDark': 'Скло · темна', 'theme.t.glassDark.hint': 'прозорі панелі з сильним розмиттям і відблисками',
    'theme.t.glassLight': 'Скло · світла', 'theme.t.glassLight.hint': 'те саме скло на світлому тлі',
    'theme.t.classic': 'Туманність', 'theme.t.classic.hint': 'пласкі панелі, бірюзовий акцент, туманність',
    'theme.t.oled': 'OLED · чорний', 'theme.t.oled.hint': 'чистий чорний без прозорості, економить батарею',
    'theme.t.contrastDark': 'Високий контраст · темна', 'theme.t.contrastDark.hint': 'непрозорі панелі, жовтий акцент, більший текст',
    'theme.t.contrastLight': 'Високий контраст · світла', 'theme.t.contrastLight.hint': 'чорний текст на білому, темно-синій акцент', 'theme.t.retro': 'Ретро 95', 'theme.t.retro.hint': 'для розваги: сірі панелі з жорсткими фасками, синій заголовок вікна, бірюзовий стіл',
    // the colour schemes shared with "Agents": the same words as there (agents/ui/src/lib/i18n/messages/appearance.ts,
    // look.*); scripts/schemes-check.mjs compares them
    'theme.scheme': 'Колірна схема', 'theme.schemeHint': 'Кожна схема містить кольори тла, тексту й акценту для світлого та темного режимів.', 'theme.chooseScheme': 'Обрати {name}', 'theme.accent.scheme': 'Із схеми', 'theme.accent.blue': 'Синій', 'theme.accent.violet': 'Фіолетовий', 'theme.accent.green': 'Зелений', 'theme.accent.orange': 'Помаранчевий', 'theme.s.retro': 'Ретро 95', 'theme.s.crt': 'Ретро-термінал', 'theme.s.classic.hint': 'Звичні кольори застосунку.', 'theme.s.graphite.hint': 'Нейтральні сірі тони та стриманий акцент.', 'theme.s.nord.hint': 'Холодний синій і м’які північні тони.', 'theme.s.dracula.hint': 'Фіолетові та рожеві акценти.', 'theme.s.monokai.hint': 'Теплий сірий і яскравий зелений.', 'theme.s.solarized.hint': 'Тепле тло та спокійний синій.', 'theme.s.contrast.hint': 'Чіткі межі та підвищений контраст.', 'theme.s.matrix.hint': 'Глибокі зелені фони та неонові зелені акценти.', 'theme.s.cyber.hint': 'Фіолетовий і темно-синій із неоновим жовтим, рожевим і бірюзовим.', 'theme.s.retro.hint': 'Сірі панелі середини 90-х: жорсткі фаски, прямі кути, темно-синій заголовок.', 'theme.s.crt.hint': 'Люмінофорний термінал 80-х: моноширинний шрифт, рамки лініями; світла — папір.',
  },
  es: {
    'theme.bg.none': 'Sin fondo', 'theme.bg.black': 'Negro', 'theme.bg.monolith': 'Monolith', 'theme.bg.monolithLockup': 'Monolith · logotipo', 'theme.bg.monolithQuiet': 'Monolith · tranquilo',
    'theme.bg.umbrelSunset': 'Umbrel · atardecer', 'theme.bg.umbrelDusk': 'Umbrel · crepúsculo tropical', 'theme.bg.umbrelDunes': 'Umbrel · dunas', 'theme.bg.umbrelAurora': 'Umbrel · aurora',
    'theme.bg.nebula': 'Nebulosa', 'theme.bg.dusk': 'Crepúsculo', 'theme.bg.forest': 'Bosque', 'theme.bg.graphite': 'Grafito', 'theme.bg.retroTeal': 'Retro · verde azulado', 'theme.bg.custom': 'Imagen propia (URL)',
    'theme.t.monolith': 'Monolith', 'theme.t.monolith.hint': 'de la marca: cristal, acento azul violeta, cosmos',
    'theme.t.umbrel': 'Umbrel', 'theme.t.umbrel.hint': 'como umbrelOS 2: dock, cuadrícula de aplicaciones, cristal oscuro sobre un paisaje, acento del fondo',
    'theme.t.glassDark': 'Cristal · oscuro', 'theme.t.glassDark.hint': 'paneles translúcidos con desenfoque intenso y reflejos',
    'theme.t.glassLight': 'Cristal · claro', 'theme.t.glassLight.hint': 'el mismo cristal sobre fondo claro',
    'theme.t.classic': 'Nebulosa', 'theme.t.classic.hint': 'paneles planos, acento turquesa, nebulosa',
    'theme.t.oled': 'OLED · negro', 'theme.t.oled.hint': 'negro puro sin transparencia, ahorra batería',
    'theme.t.contrastDark': 'Alto contraste · oscuro', 'theme.t.contrastDark.hint': 'paneles opacos, acento amarillo, texto más grande',
    'theme.t.contrastLight': 'Alto contraste · claro', 'theme.t.contrastLight.hint': 'texto negro sobre blanco, acento azul marino', 'theme.t.retro': 'Retro 95', 'theme.t.retro.hint': 'por diversión: paneles grises con biseles duros, barra de título azul marino, escritorio verde azulado',
    // the colour schemes shared with "Agents": the same words as there (agents/ui/src/lib/i18n/messages/appearance.ts,
    // look.*); scripts/schemes-check.mjs compares them
    'theme.scheme': 'Esquema de colores', 'theme.schemeHint': 'Cada esquema incluye colores de fondo, texto y acento para los modos claro y oscuro.', 'theme.chooseScheme': 'Elegir {name}', 'theme.accent.scheme': 'Del esquema', 'theme.accent.blue': 'Azul', 'theme.accent.violet': 'Violeta', 'theme.accent.green': 'Verde', 'theme.accent.orange': 'Naranja', 'theme.s.retro': 'Retro 95', 'theme.s.crt': 'Terminal retro', 'theme.s.classic.hint': 'Los colores habituales de la aplicación.', 'theme.s.graphite.hint': 'Grises neutros con un acento discreto.', 'theme.s.nord.hint': 'Azules fríos y tonos nórdicos suaves.', 'theme.s.dracula.hint': 'Acentos violetas y rosas.', 'theme.s.monokai.hint': 'Gris cálido y verde intenso.', 'theme.s.solarized.hint': 'Fondos cálidos y azul equilibrado.', 'theme.s.contrast.hint': 'Bordes definidos y mayor contraste.', 'theme.s.matrix.hint': 'Fondos verde profundo y acentos verde neón.', 'theme.s.cyber.hint': 'Violeta y azul marino con amarillo, rosa y cian neón.', 'theme.s.retro.hint': 'Paneles grises de mediados de los 90: biseles marcados, esquinas rectas y barra de título azul marino.', 'theme.s.crt.hint': 'Terminal de fósforo de los 80: letra monoespaciada y marcos de línea; el modo claro, en papel.',
  },
});
