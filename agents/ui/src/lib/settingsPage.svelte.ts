// The sub-page of a tab of "Settings" (the page of an MCP server, of a skill). It has an entry of its own in the browser's
// history, as a subagent's feed of a conversation has (Chat.svelte `showAgent`): the browser's Back returns to the list, and
// so does the page's own "Back". The entry carries the page in `history.state.settingsPage` (`<tab>:<id>`); a tab that is
// left with its page open takes the key out of the entry, so that no other part of the app reads it.

type HState = Record<string, unknown> | null;

export class SettingsPage {
  id = $state<string | null>(null);
  /** where the list was scrolled to when a page was opened: the list comes back there */
  private listTop = 0;
  constructor(private readonly tab: string) {}
  private scroll(top: number) { requestAnimationFrame(() => document.querySelector('.main > .content')?.scrollTo({ top })); }
  private set(id: string | null) {
    if (id === this.id) return;
    if (this.id === null) this.listTop = document.querySelector('.main > .content')?.scrollTop ?? 0;
    this.id = id; this.scroll(id === null ? this.listTop : 0);
  }
  private here(): string | null {
    const s = (history.state as HState)?.settingsPage;
    return typeof s === 'string' && s.startsWith(`${this.tab}:`) ? s.slice(this.tab.length + 1) : null;
  }
  open(id: string) {
    const st = { ...((history.state as HState) ?? {}), settingsPage: `${this.tab}:${id}` };
    if (this.here() !== null) history.replaceState(st, ''); else history.pushState(st, '');
    this.set(id);
  }
  /** "Back" of the page, and the page whose thing is gone (a server removed, a skill deleted) */
  back() { if (this.here() !== null) history.back(); else this.set(null); }
  /** Called once the tab is shown: a page reloaded at its entry opens again; returns the cleanup. */
  mount(): () => void {
    this.id = this.here();
    const pop = () => { this.set(this.here()); };
    window.addEventListener('popstate', pop);
    return () => {
      window.removeEventListener('popstate', pop);
      if (this.here() !== null) { const { settingsPage: _gone, ...rest } = (history.state as Record<string, unknown>) ?? {}; history.replaceState(rest, ''); }
    };
  }
}
