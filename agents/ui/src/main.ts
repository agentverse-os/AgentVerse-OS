import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import './lib/appearance.css';
mount(App, { target: document.getElementById('app')! });
// The "Agents" service worker: the shell offline. A new worker takes the page over at once (skipWaiting +
// clientsClaim); a new build is announced by the "UI updated" banner, not by the worker. It is registered by hand. The
// plugin's own registration (virtual:pwa-register, registerType 'autoUpdate') reloads the page whenever a worker takes
// it over from another one — and "another one" is also the Desktop's worker (scope "/") on the first visit, and the
// worker of the previous build after every release. That page had just come from the network, so the reload gave
// nothing, and it cost the launch its parameters: the address had been cleaned by then, and the shortcuts of the
// installed app (?section=inbox, ?new=1) opened the plain screen.
if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator && !import.meta.env.DEV) {
  navigator.serviceWorker.register(`${import.meta.env.BASE_URL}sw.js`, { scope: import.meta.env.BASE_URL }).catch(() => {});
}
