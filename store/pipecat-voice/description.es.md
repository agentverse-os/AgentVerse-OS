**Pipecat Voice** es un asistente de voz que se abre en una ventana de Cloud OS: pulsa «Connect», permite el micrófono y habla. Dentro está [Pipecat](https://github.com/pipecat-ai/pipecat), un framework abierto de Daily para agentes de voz y multimodales, con un cliente WebRTC incorporado.

De qué se compone:

- **STT** — faster-whisper mediante [speaches](https://github.com/speaches-ai/speaches), por defecto `Systran/faster-whisper-small` (rápido en CPU, muchos idiomas);
- **TTS** — voces de Piper, también en speaches (por defecto las rusas irina, denis, dmitri y ruslan); para inglés se puede cambiar a Kokoro;
- **LLM** — cualquier dirección compatible con OpenAI. Lo recomendado: instala **LiteLLM** de esta misma lista e indica su dirección y su clave en los ajustes; así la voz funciona sobre tus suscripciones de Claude, Codex o Gemini;
- **VAD** — Silero, que detecta las pausas del habla en el propio bot.

Todo es local salvo el LLM. La primera instalación tarda unos minutos: se compila la imagen de Pipecat y se descargan los modelos. La voz, el idioma, los modelos y la instrucción de sistema se cambian en la pestaña «Ajustes» y se aplican al volver a desplegar.
