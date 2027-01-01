// Toasts: short action confirmations in the bottom right corner. One may carry a button (an answer recorded that waits for a conversation
// of the bot — "Open the bot"): it stays longer, so that the button can be pressed. `stay` — one stays until the owner closes it or
// presses its button (a bot's call).
export type ToastAction = { label: string; run: () => void };
export type Toast = { id: number; text: string; kind: 'ok' | 'bad' | 'info'; action?: ToastAction; stay?: boolean };
class Toasts {
  list = $state<Toast[]>([]);
  private n = 0;
  push(text: string, kind: Toast['kind'] = 'ok', action?: ToastAction, stay = false): number {
    const id = ++this.n;
    this.list.push({ id, text, kind, ...(action ? { action } : {}), ...(stay ? { stay } : {}) });
    if (!stay) setTimeout(() => { this.list = this.list.filter(t => t.id !== id); }, action ? 9000 : 3400);
    return id;
  }
  drop(id: number) { this.list = this.list.filter(t => t.id !== id); }
}
export const toasts = new Toasts();
export const toast = (text: string, kind: Toast['kind'] = 'ok', action?: ToastAction, stay = false) => toasts.push(text, kind, action, stay);
