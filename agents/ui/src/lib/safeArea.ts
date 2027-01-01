// What the device takes from the edges of the screen — the notch, the rounded corners, the home bar — in CSS pixels: the
// variables `--sat`, `--sar`, `--sab`, `--sal` of app.css, read in one place from `env(safe-area-inset-*)`. The frame keeps
// clear of them in CSS (app.css `.app`); what a script places in the window — the menu, the popover of the composer's form —
// keeps clear of them with these numbers. All four are 0 on a screen without them and in a browser's tab that does not
// reach under them.
export type Insets = { top: number; right: number; bottom: number; left: number };
let probe: HTMLElement | null = null;
export function safeInsets(): Insets {
  if (typeof document === 'undefined' || !document.body) return { top: 0, right: 0, bottom: 0, left: 0 };
  if (!probe?.isConnected) {
    probe = document.createElement('div'); probe.setAttribute('aria-hidden', 'true');
    probe.style.cssText = 'position:fixed;left:0;top:0;width:0;height:0;visibility:hidden;pointer-events:none;padding:var(--sat,0px) var(--sar,0px) var(--sab,0px) var(--sal,0px)';
    document.body.appendChild(probe);
  }
  const cs = getComputedStyle(probe); const px = (v: string) => Math.max(0, parseFloat(v) || 0);
  return { top: px(cs.paddingTop), right: px(cs.paddingRight), bottom: px(cs.paddingBottom), left: px(cs.paddingLeft) };
}
