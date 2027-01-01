import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { VitePWA } from 'vite-plugin-pwa';

// In dev the API is proxied to cloudd (CLOUDD_URL), in prod cloudd itself serves these
// statics under /.
export default defineConfig({
  plugins: [
    svelte(),
    VitePWA({
      registerType: 'autoUpdate',
      // One installed app, two modes: the Desktop at "/" and "Agents" at "/agents/". It starts in
      // "Agents" (the page there sends on to "/" when the Desktop mode was chosen on this device). The id is what this
      // manifest had implicitly while its start_url was "/": an installed Desktop becomes this app in place instead of
      // staying a second one. Everything the "Agents" manifest carried lives here now — shortcuts, share_target,
      // launch_handler; agents/ui links this very file. The words are in English here; the core hands the file
      // out in the owner's language (cloudd api.rs `manifest`).
      manifest: {
        id: '/', name: 'AgentVerse OS', short_name: 'AgentVerse OS', description: 'AgentVerse OS: the agents and the desktop of your server',
        start_url: '/agents/?src=pwa', scope: '/', display: 'standalone', orientation: 'any', lang: 'en',
        background_color: '#121416', theme_color: '#121416', categories: ['productivity', 'developer tools'],
        // an app that is already open is brought forward as it is — in whichever mode it shows
        launch_handler: { client_mode: ['focus-existing', 'auto'] },
        // shortcuts open their place and leave the remembered mode alone
        shortcuts: [
          { name: 'New chat', short_name: 'New', description: 'A chat with an agent in a workspace', url: '/agents/?new=1', icons: [{ src: '/agents/icon-192.png', sizes: '192x192', type: 'image/png' }] },
          { name: 'Inbox', short_name: 'Inbox', description: 'Permission requests and finished turns', url: '/agents/?section=inbox', icons: [{ src: '/agents/icon-192.png', sizes: '192x192', type: 'image/png' }] },
          { name: 'Chat', short_name: 'Chat', description: 'A simple chat with a model', url: '/agents/?section=chat', icons: [{ src: '/agents/icon-192.png', sizes: '192x192', type: 'image/png' }] },
          { name: 'Desktop', short_name: 'Desktop', description: 'Projects, apps and settings of the server', url: '/?src=shortcut', icons: [{ src: '/icon-192.png', sizes: '192x192', type: 'image/png' }] },
        ],
        // what the phone shares goes to "Agents" (agents/src/share.rs)
        share_target: { action: '/agents/share', method: 'POST', enctype: 'multipart/form-data',
          params: { title: 'title', text: 'text', url: 'url', files: [{ name: 'files', accept: ['image/*', 'text/plain', 'text/markdown', 'application/pdf'] }] } },
        icons: [{ src: '/icon-192.png', sizes: '192x192', type: 'image/png' }, { src: '/icon-512.png', sizes: '512x512', type: 'image/png', purpose: 'any' }, { src: '/icon-512-maskable.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' }],
      },
      workbox: {
        // The shell is network-first (after a deploy the new version arrives at once), the cache only as an
        // offline fallback. Only hashed assets go into the precache; index.html and /api/ do not.
        globPatterns: ['assets/*.{js,css}', '*.png'],
        globIgnores: ['**/node_modules/**/*', 'wallpaper-*.webp'],  // wallpapers (landscape and portrait, 150–350 KB each) — not in the precache but cached on access; StaleWhileRevalidate — after an image change the device pulls the new one at the next open
        navigateFallback: null,
        runtimeCaching: [
          // only the Desktop shell ("/"): the "Agents" app on /agents/ lives at its own service, and its index.html through this
          // service worker (scope "/") was served on a slow network from the cloudos-shell cache — the phone showed the old UI
          // kept under the address without its parameters ("/?src=shortcut" is the same page as "/"): one copy, and it opens
          // offline by any of them the login page (/login and /login/*, the core's) is not the shell: it is never kept nor
          // answered from a cache — this worker leaves it to the network (it is in no precache list, and no other rule matches
          // it) only a 200 is kept: without a session the core answers "/" with a 303 to the login page, which the worker sees
          // as an opaque redirect (status 0) — kept, it opened nothing offline and sent a logged-in owner on a slow network
          // through the login page
          { urlPattern: ({ request, url }) => request.mode === 'navigate' && !url.pathname.startsWith('/agents') && url.pathname !== '/login' && !url.pathname.startsWith('/login/'), handler: 'NetworkFirst', options: { cacheName: 'cloudos-shell', networkTimeoutSeconds: 4, cacheableResponse: { statuses: [200] },
            plugins: [{ cacheKeyWillBeUsed: async ({ request }) => { const u = new URL(request.url); u.search = ''; return u.href; } }] } },
          { urlPattern: ({ url }) => /\/wallpaper-[\w-]+\.webp$/.test(url.pathname), handler: 'StaleWhileRevalidate', options: { cacheName: 'cloudos-wallpapers', expiration: { maxEntries: 24, maxAgeSeconds: 30 * 24 * 3600 } } },
          // self-hosted fonts (public/fonts): not in the precache, cached on first use — the names never change
          { urlPattern: ({ url }) => /\/fonts\/[\w-]+\.woff2$/.test(url.pathname), handler: 'CacheFirst', options: { cacheName: 'cloudos-fonts', expiration: { maxEntries: 16, maxAgeSeconds: 365 * 24 * 3600 } } },
        ],
        cleanupOutdatedCaches: true,
      },
    }),
  ],
  server: { proxy: { '/api': process.env.CLOUDD_URL ?? 'http://127.0.0.1:7100' } },
});
