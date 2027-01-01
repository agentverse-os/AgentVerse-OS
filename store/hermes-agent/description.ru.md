# Hermes Agent

Официальный образ [Hermes Agent](https://github.com/NousResearch/hermes-agent) от Nous Research последней версии (v2026.9.24) с официальным
Web Dashboard. В отличие от варианта из каталога Coolify («Hermes Agent With Webui»: сторонний веб-чат поверх агента трёхмесячной давности)
здесь один контейнер и всё родное.

**Что внутри**

- Дашборд на вкладке «Открыть»: **Chat** — терминал агента в браузере (xterm.js), **Sessions** — история с инструментами, **Config** —
  редактор `config.yaml`, **API Keys** — ключи провайдеров, **Skills/MCP**, **Cron**, **Logs**, **Analytics**, **Channels** — Telegram,
  Discord, Slack, WhatsApp, Signal, **System** — обновления и обслуживание.
- Gateway мессенджеров запущен постоянно.
- OpenAI-совместимый API самого агента на `http://hermes:8642` внутри Cloud OS (ключ — настройка «ключ API Hermes»).

**Первый запуск**

1. Откройте приложение, войдите: логин `admin`, пароль из данных для входа.
2. Провайдер LLM: либо подключите LLM-шлюз на вкладке «Связи» карточки (адрес и ключ подставятся в окружение), либо укажите свой ключ на
   вкладке API Keys дашборда. Затем в Config выберите модель.
3. Мессенджеры — вкладка Channels.

**Данные** — `tank/apps/hermes-agent/data`: `.env`, `config.yaml`, `sessions/`, `memories/`, `skills/`. Обновление — смена тега образа
в compose; образ мигрирует конфиг сам.
