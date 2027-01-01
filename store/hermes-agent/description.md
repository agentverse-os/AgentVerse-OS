# Hermes Agent

The official image of [Hermes Agent](https://github.com/NousResearch/hermes-agent) by Nous Research, latest version (v2026.9.24), with the
official Web Dashboard. Unlike the entry of the Coolify catalog ("Hermes Agent With Webui": a third-party web chat on top of an agent three
months old), this is one container with everything native.

**What is inside**

- The dashboard on the tab "Open": **Chat** — the terminal of the agent in the browser (xterm.js), **Sessions** — the history with the tools,
  **Config** — an editor of `config.yaml`, **API Keys** — the keys of the providers, **Skills/MCP**, **Cron**, **Logs**, **Analytics**,
  **Channels** — Telegram, Discord, Slack, WhatsApp, Signal, **System** — updates and maintenance.
- The gateway of the messengers runs all the time.
- An OpenAI-compatible API of the agent itself at `http://hermes:8642` within Cloud OS (the key is the setting "Hermes API key").

**First start**

1. Open the app and sign in: login `admin`, the password is in the sign-in data.
2. The LLM provider: link an LLM gateway on the tab "Links" of the card (the address and the key go into the environment), or give your own key on
   the tab API Keys of the dashboard. Then choose a model in Config.
3. The messengers are on the tab Channels.

**Data** — `tank/apps/hermes-agent/data`: `.env`, `config.yaml`, `sessions/`, `memories/`, `skills/`. To update, change the tag of the image in
the compose; the image migrates the configuration by itself.
