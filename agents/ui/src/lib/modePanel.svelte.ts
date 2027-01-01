// The one "Mode" form of the app (ModePanel.svelte). A composer does not draw the form inside itself: its ancestors — a
// conversation card, the thread column — have `overflow` and `container-type`, and a fixed box inside them is cut and
// positioned against them, not against the screen. The form is mounted into the root element of the app instead (a node of
// its own there, next to the menu and the toasts), where the theme tokens of the page still reach it. Several composers can
// be on screen at once (the canvas); the form is one: opening it from another composer closes the first.
import { mount, unmount } from 'svelte';
import ModePanel, { type ModePanelProps } from './ModePanel.svelte';
import { touch } from './state.svelte';

/** What a composer hands over. The values are getters over its own reactive state: the form reads them on every change, so
 *  a mode switched from another device, or by the engine itself, shows in the open form. */
export type ModePanelSource = Omit<ModePanelProps, 'ask' | 'onclose'>;
export interface ModePanelOpen {
  /** The control the form was opened from: the focus goes back to it when the form closes. */
  opener?: HTMLElement | null;
  /** Where the focus goes if the opener is gone by then (a button hidden by a narrower layout): the message field. */
  fallback?: HTMLElement | null;
}

class ModePanelHost {
  /** Whose form is open — a token of the composer; it compares the token with its own for `aria-expanded`. Raw state: the
   *  token is told by identity, and a deep-reactive copy of it would be another object. */
  owner = $state.raw<object | null>(null);
  private ask = $state(0);
  private view: Record<string, unknown> | null = null;
  private host: HTMLElement | null = null;
  private opener: HTMLElement | null = null;
  private fallback: HTMLElement | null = null;

  open(owner: object, source: ModePanelSource, how: ModePanelOpen) {
    // a control of the same composer asks for the form while it is open: the form stays, the focus moves into it
    if (this.view && this.owner === owner) { this.ask++; if (how.opener) this.opener = how.opener; return; }
    this.close();
    const app = document.getElementById('app'); if (!app) return;
    // A node of its own in the app root: what Svelte hangs on a mount target (its event delegation, the anchor of the
    // component) comes and goes with the form and does not mix with the app's own
    const target = app.appendChild(document.createElement('div')); target.className = 'mode-panel-host';
    this.owner = owner; this.opener = how.opener ?? null; this.fallback = how.fallback ?? null;
    const self = this;
    const props: ModePanelProps = {
      get adapter() { return source.adapter; }, get caps() { return source.caps; },
      get mode() { return source.mode; }, get cacheTtl() { return source.cacheTtl; },
      get anchor() { return source.anchor; },
      get ask() { return self.ask; },
      setMode: source.setMode, setCache: source.setCache,
      toPermissions: source.toPermissions, lateError: source.lateError,
      onclose: () => self.close(owner),
    };
    this.view = mount(ModePanel, { target, props }); this.host = target;
  }
  /** The button that opened the form closes it. */
  toggle(owner: object, source: ModePanelSource, how: ModePanelOpen) {
    if (this.view && this.owner === owner) this.close(owner); else this.open(owner, source, how);
  }
  /** With an owner — only if the open form is that composer's (a composer that goes away must not close another's form). */
  close(owner?: object) {
    if (!this.view || (owner && this.owner !== owner)) return;
    const view = this.view, host = this.host, opener = this.opener, fallback = this.fallback;
    this.view = null; this.host = null; this.owner = null; this.opener = null; this.fallback = null;
    void unmount(view); host?.remove();
    // After the form is gone and the app behind a sheet is reachable again. Not when the focus is already somewhere on
    // purpose — a tap on another control is what closed the form.
    queueMicrotask(() => {
      const held = document.activeElement;
      if (held && held !== document.body && held.isConnected) return;
      const shown = (el: HTMLElement | null) => !!el && el.isConnected && el.getClientRects().length > 0;
      // On a touch screen the focus never goes into a text field: the keyboard would come up over the conversation
      const to = shown(opener) ? opener : touch() ? null : shown(fallback) ? fallback : null;
      if (to && !(touch() && (to instanceof HTMLTextAreaElement || to instanceof HTMLInputElement))) to.focus({ preventScroll: true });
    });
  }
}
export const modePanel = new ModePanelHost();
