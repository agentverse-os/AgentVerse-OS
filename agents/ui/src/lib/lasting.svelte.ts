/** What is made here lives as long as the app, whichever view asks for it first. Svelte binds a value derived in a class to the effect it was made in: an object that is kept and shown again would stand still from the moment
 *  the first view of it is left — a run that went on was not shown, a bot that was deleted stayed. (Without a browser, as some checks run the modules, there are no effects: then it is simply made) */
export function lasting<T extends object>(make: () => T): T { const box: { it?: T } = {}; $effect.root(() => { box.it = make(); }); return box.it ?? make(); }
