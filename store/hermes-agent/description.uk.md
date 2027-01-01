# Hermes Agent

Офіційний образ [Hermes Agent](https://github.com/NousResearch/hermes-agent) від Nous Research останньої версії (v2026.9.24) з офіційним
Web Dashboard. На відміну від варіанта з каталогу Coolify («Hermes Agent With Webui»: сторонній вебчат поверх агента тримісячної давнини),
тут один контейнер і все рідне.

**Що всередині**

- Дашборд на вкладці «Відкрити»: **Chat** — термінал агента в браузері (xterm.js), **Sessions** — історія з інструментами, **Config** —
  редактор `config.yaml`, **API Keys** — ключі постачальників, **Skills/MCP**, **Cron**, **Logs**, **Analytics**, **Channels** — Telegram,
  Discord, Slack, WhatsApp, Signal, **System** — оновлення й обслуговування.
- Gateway месенджерів працює постійно.
- OpenAI-сумісний API самого агента на `http://hermes:8642` усередині Cloud OS (ключ — налаштування «ключ API Hermes»).

**Перший запуск**

1. Відкрийте застосунок, увійдіть: логін `admin`, пароль із даних для входу.
2. Постачальник LLM: або підключіть LLM-шлюз на вкладці «Зв’язки» картки (адреса й ключ підставляться в оточення), або вкажіть свій ключ на
   вкладці API Keys дашборда. Потім у Config виберіть модель.
3. Месенджери — вкладка Channels.

**Дані** — `tank/apps/hermes-agent/data`: `.env`, `config.yaml`, `sessions/`, `memories/`, `skills/`. Оновлення — зміна тегу образу
в compose; образ мігрує конфіг сам.
