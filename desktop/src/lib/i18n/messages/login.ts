// The panel login: the one entry of the Desktop that leads to "Settings → Sign-in and devices" in "Agents"
// (Settings.svelte, the "System" card) — the screens themselves live there only.
import { defineMessages } from '../define';
export default defineMessages({
  en: {
    'settings.login': 'Sign-in and devices',
    'settings.loginHint': 'Passkeys, devices and sessions of the panel. Opens in the “Agents” mode.',
    'settings.loginOpen': 'Open',
  },
  ru: {
    'settings.login': 'Вход и устройства',
    'settings.loginHint': 'Ключи входа, устройства и сеансы панели. Открывается в режиме «Агенты».',
    'settings.loginOpen': 'Открыть',
  },
  uk: {
    'settings.login': 'Вхід і пристрої',
    'settings.loginHint': 'Ключі входу, пристрої та сеанси панелі. Відкривається в режимі «Агенти».',
    'settings.loginOpen': 'Відкрити',
  },
  es: {
    'settings.login': 'Acceso y dispositivos',
    'settings.loginHint': 'Llaves de acceso, dispositivos y sesiones del panel. Se abre en el modo «Agentes».',
    'settings.loginOpen': 'Abrir',
  },
});
