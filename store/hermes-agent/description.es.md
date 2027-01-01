# Hermes Agent

La imagen oficial de [Hermes Agent](https://github.com/NousResearch/hermes-agent) de Nous Research, última versión (v2026.9.24), con el Web
Dashboard oficial. A diferencia de la entrada del catálogo de Coolify («Hermes Agent With Webui»: un chat web de terceros sobre un agente de
hace tres meses), aquí hay un solo contenedor y todo es nativo.

**Qué incluye**

- El panel en la pestaña «Abrir»: **Chat** — el terminal del agente en el navegador (xterm.js), **Sessions** — el historial con las
  herramientas, **Config** — un editor de `config.yaml`, **API Keys** — las claves de los proveedores, **Skills/MCP**, **Cron**, **Logs**,
  **Analytics**, **Channels** — Telegram, Discord, Slack, WhatsApp, Signal, **System** — actualizaciones y mantenimiento.
- El gateway de los mensajeros funciona siempre.
- Una API compatible con OpenAI del propio agente en `http://hermes:8642` dentro de Cloud OS (la clave es el ajuste «clave de la API de Hermes»).

**Primer inicio**

1. Abre la aplicación e inicia sesión: usuario `admin`, la contraseña está en los datos de acceso.
2. El proveedor de LLM: conecta un gateway LLM en la pestaña «Enlaces» de la tarjeta (la dirección y la clave pasan al entorno) o pon tu propia
   clave en la pestaña API Keys del panel. Después elige un modelo en Config.
3. Los mensajeros están en la pestaña Channels.

**Datos** — `tank/apps/hermes-agent/data`: `.env`, `config.yaml`, `sessions/`, `memories/`, `skills/`. Para actualizar, cambia la etiqueta de la
imagen en el compose; la imagen migra sola la configuración.
