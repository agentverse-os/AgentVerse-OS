import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { VitePWA } from 'vite-plugin-pwa';

// The "Agents" app lives under /agents/ behind the edge; the statics are served by the cloudos-agents service
// (rust-embed from ui/dist). In dev the API is proxied to the service (AGENTS_URL), which talks to the core
// itself.
/** @xterm/xterm 6.0.0: in InputHandler.requestMode (DECRQM — `CSI ? Ps $ p`, that is how bubbletea/agy, ratatui and others
 *  ask for mode support)
 * there is a dead enum IIFE `let r; (P => …)(r ||= {})`. On minification esbuild drops `let r` but keeps the assignment —
 * `void 0 || (r = {})` → a ReferenceError in strict mode, the xterm parser crashes mid-chunk, and the terminal write queue
 * freezes forever (the very first `?2026$p` request from agy crashed the card: the TUI did not render, input did not get
 * through). The dead statement is removed before minification; if the pattern disappears after an xterm update — a build
 * warning. */
function xtermDecrqmFix(): Plugin {
  return {
    name: 'xterm-decrqm-fix', enforce: 'pre',
    transform(code, id) {
      if (!/@xterm\/xterm\/lib\/xterm\.mjs$/.test(id)) return;
      const re = /let ([A-Za-z_$][\w$]*);\(([A-Za-z_$][\w$]*)=>\(\2\[\2\.NOT_RECOGNIZED=0\]=[^;]*?\)\)\(\1\|\|=\{\}\);/;
      if (!re.test(code)) { this.warn('xterm-decrqm-fix: the pattern was not found — check requestMode in the build after an update of @xterm/xterm'); return; }
      return { code: code.replace(re, ''), map: null };
    },
  };
}

export default defineConfig({
  base: '/agents/',
  plugins: [
    xtermDecrqmFix(),
    svelte(),
    // Own service worker with scope /agents/: the installed app opens offline — the shell from the cache, conversations
    // from IndexedDB. The rule — the network first, the cache only as a fallback: only hashed assets and icons go into
    // the precache; index.html and /agents/api/ do not, navigations — NetworkFirst.
    VitePWA({
      registerType: 'autoUpdate',
      injectRegister: null,              // registration — in main.ts (virtual:pwa-register)
      manifest: false,                   // own manifest: public/manifest.webmanifest, linked from index.html
      workbox: {
        // only entry chunks and icons go into the precache (~1.6 MB); lazy chunks (mermaid, elk, katex — another ~6 MB) are cached on
        // access. Our own WebAssembly modules are small and go in too: they work offline from the first start ; the large third-party
        // ones never do
        globPatterns: ['assets/index-*.{js,css}', 'assets/logic-*.wasm', 'assets/audio-*.wasm', '*.{png,svg}'],
        // the entry chunk went past workbox's 2 MiB with the bots' tasks and questions, and to 3 MiB with the conversation by voice:
        // it must stay in the precache — the installed app opens offline from it —, so the limit is raised, not a chunk left out
        maximumFileSizeToCacheInBytes: 4 * 1024 * 1024,
        globIgnores: ['**/node_modules/**/*'],
        navigateFallback: null,
        runtimeCaching: [
          // The shell is one page whatever the parameters in the address (the start of the installed app is /agents/?src=pwa,
          // shortcuts and notifications carry their own): it is kept under the address without them, so an address never
          // opened before still opens offline, and there is one copy to keep fresh, not one per address. only a 200 is kept :
          // without a session the service answers the shell with a 303 to the login page — an opaque redirect (status 0) to
          // the worker, which would replace the shell an offline start needs
          { urlPattern: ({ request, url }) => request.mode === 'navigate' && url.pathname.startsWith('/agents') && !url.pathname.startsWith('/agents/api'), handler: 'NetworkFirst', options: { cacheName: 'agents-shell', networkTimeoutSeconds: 3, cacheableResponse: { statuses: [200] },
            plugins: [{ cacheKeyWillBeUsed: async ({ request }) => { const u = new URL(request.url); u.search = ''; return u.href; } }] } },
          // hashed assets are immutable — from the cache if already seen (offline opens even the diagrams already drawn)
          { urlPattern: ({ url }) => url.pathname.startsWith('/agents/assets/'), handler: 'CacheFirst', options: { cacheName: 'agents-assets', expiration: { maxEntries: 80, maxAgeSeconds: 30 * 24 * 3600 } } },
        ],
        cleanupOutdatedCaches: true,
        skipWaiting: true,
        clientsClaim: true,
        // push, notification clicks, background sending of the outbox — a separate file next to the worker
        importScripts: ['sw-extra.js'],
      },
    }),
  ],
  build: { outDir: 'dist', emptyOutDir: true },
  server: { proxy: { '/agents/api': { target: process.env.AGENTS_URL ?? 'http://127.0.0.1:7300', ws: true } } },
});
