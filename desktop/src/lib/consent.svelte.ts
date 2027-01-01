// The owner's consent to host access, one per window that deploys apps (Store, the app window, Updates): `req` is the open
// dialog (HostAccessDialog), `ask` opens it, `guard` runs a call and, when the core refuses it with 409 `host_access_required`,
// asks about what the core listed and repeats the call once the owner agreed.
import { api, HostAccessError, type AppView, type HostAccessItem } from './api';
import { consentItems, acceptedOf } from './hostAccess';

/** install — before an install ("Allow and install"); apply — a change the core refused ("Allow and apply"); keep — the review
 *  of an acceptance the core recorded itself at the update ("Allow"). */
export type ConsentMode = 'install' | 'apply' | 'keep';
export interface ConsentReq { name: string; title: string; items: HostAccessItem[]; accepted: string[]; mode: ConsentMode; done: (v: AppView | null) => void }
/** Who is asked about: the app as the window knows it, or only its name and title (the Updates window has no AppView). */
export type ConsentApp = AppView | { name: string; title: string };
const isView = (a: ConsentApp): a is AppView => 'manifest' in a;

export class Consent {
  req = $state<ConsentReq | null>(null);
  /** Opens the dialog. Resolves with the app as the core answered after it recorded the consent, or null — the owner
   *  cancelled. A second call while a dialog is open cancels the first one. */
  ask(app: ConsentApp, title: string, items: HostAccessItem[], mode: ConsentMode): Promise<AppView | null> {
    this.req?.done(null);
    return new Promise(resolve => {
      this.req = { name: app.name, title, items, accepted: isView(app) ? acceptedOf(app) : [], mode, done: (v) => { this.req = null; resolve(v); } };
    });
  }
  /** Runs `action`; a 409 `host_access_required` opens the dialog with the items the core listed and the action runs again
   *  after the consent. undefined — the owner cancelled (nothing was deployed or saved: the core refuses as a whole). A refusal
   *  that asks only for keys the owner has just accepted is not asked again — it goes to the caller as an error. */
  async guard<T>(app: ConsentApp, title: string, action: () => Promise<T>, mode: ConsentMode = 'apply'): Promise<T | undefined> {
    let agreed: string[] | null = null;
    for (let round = 0; ; round++) {
      try { return await action(); }
      catch (e) {
        if (!(e instanceof HostAccessError) || round >= 3 || (agreed && e.missing.every(m => agreed!.includes(m.key)))) throw e;
        // the core's own view: what is accepted now and whether it was accepted by the core at the update
        const fresh = await api.app(e.app ?? app.name).catch(() => null);
        const items = consentItems(fresh, e.missing);
        const base: ConsentApp = fresh ?? app;
        const v = await this.ask(base, title, items, mode);
        if (!v) return undefined;
        agreed = items.map(i => i.key);
      }
    }
  }
}
