// The titles of the system windows as sessions saved before the languages hold them: such a window gets a key of the dictionaries on load (windows.svelte.ts).
export const LEGACY_TITLES: Record<string, string> = { 'Проекты': 'projects', 'Store': 'store', 'Система': 'system', 'Настройки': 'settings', 'Файлы': 'files', 'Пароли и доступы': 'vault', 'Первый запуск': 'setup', 'Обновления': 'updates', 'Готово': 'appready' };

/** What the importers of the catalog say in a manifest, and how they said it before the languages (the manifests of the apps installed then): a key of messages/store.ts */
export const CATALOG: [RegExp, string][] = [
  [/^default: (?<v>.*)$/, 'store.said.default'], [/^по умолчанию: (?<v>.*)$/, 'store.said.default'],
  [/^a variable of the Umbrel catalog with no default value$/, 'store.said.noDefault'], [/^переменная каталога Umbrel без значения по умолчанию$/, 'store.said.noDefault'],
  [/^port (?<p>.*) is not published: access only through edge\/gate$/, 'store.said.port'], [/^порт (?<p>.*) не публикуется: доступ только через edge\/gate$/, 'store.said.port'],
  [/^(?<s>.*): docker\.sock is replaced with a read-only proxy (?<h>\(.*\))$/, 'store.said.sock'], [/^(?<s>.*): docker\.sock заменён на read-only прокси (?<h>\(.*\))$/, 'store.said.sock'],
  [/^(?<s>.*): env_file of the catalog is ignored .*$/, 'store.said.env'], [/^(?<s>.*): env_file из каталога проигнорирован .*$/, 'store.said.env'],
  [/^(?<s>.*): network_mode=(?<m>\w+) of the catalog$/, 'store.said.net'], [/^(?<s>.*): network_mode=(?<m>\w+) из каталога$/, 'store.said.net'],
  [/^mounts \/var\/run\/docker\.sock of the host .*$/, 'store.said.hostSock'], [/^монтирует \/var\/run\/docker\.sock хоста .*$/, 'store.said.hostSock'],
  [/^the default password of the app image .*$/, 'store.said.password'], [/^пароль по умолчанию из образа приложения .*$/, 'store.said.password'],
];
