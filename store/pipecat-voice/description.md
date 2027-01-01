**Pipecat Voice** is a voice assistant that opens right in a window of Cloud OS: press "Connect", allow the microphone and talk. Inside is [Pipecat](https://github.com/pipecat-ai/pipecat), an open framework for voice and multimodal agents by Daily, with a WebRTC client built in.

What it is made of:

- **STT** — faster-whisper through [speaches](https://github.com/speaches-ai/speaches), `Systran/faster-whisper-small` by default (fast on a CPU, many languages);
- **TTS** — Piper voices in speaches as well (the Russian irina, denis, dmitri and ruslan by default); for English switch to Kokoro;
- **LLM** — any OpenAI-compatible address. The recommended way: install **LiteLLM** from this same list and give its address and key in the settings, then the voice works on top of your Claude, Codex or Gemini subscriptions;
- **VAD** — Silero, which finds the pauses in speech right in the bot.

Everything is local but the LLM. The first installation takes a few minutes: the Pipecat image is built and the models are downloaded. The voice, the language, the models and the system prompt are changed on the tab "Settings" and applied by deploying again.
