// What the start of the app has of a bot's new engine: the loading of its part (botEnginePart.ts — the question, the words) and its words once they are here.
// Most of the time no bot changes its engine: neither is worth the start of the app (as the block "Jobs" of a bot, botJobsLite.ts).
import type { EngineSwitch } from './engineNext';
type Part = typeof import('./botEnginePart');
class BotEngine {
  part = $state.raw<Part | null>(null);
  private failed = $state(false);
  private going: Promise<Part> | null = null;
  /** the part, asked once; one that did not come — no connection, the app was updated — is asked again the next time */
  load(): Promise<Part> { return (this.going ??= import('./botEnginePart').then((m) => { this.failed = false; return (this.part = m); }, (e: unknown) => { this.going = null; this.failed = true; throw e; })); }
  /** what came of the change for the main chat: nothing while the words are on their way, the service's own when they did not come */
  said(s: EngineSwitch): string { return this.part ? this.part.saidWords(s) : this.failed ? s.note : ''; }
}
export const botEngine = new BotEngine();
