// The marks of the services in the catalog of MCP servers (the marks): the files of `mcp-brands/` — where each came from
// and what was done to it is said in its README — turned into `data:` addresses at build time, by the catalog entry's id.
// They travel inside the app: nothing is fetched from outside, and the content policy would not let it be (`img-src
// 'self' data: blob:`). This module is loaded on demand (McpServers.svelte): the marks stay out of the entry chunk, which
// the installed app must keep within the offline cache's limit; until they are there, and for an entry without a file,
// the tile shows its two letters.
const files = import.meta.glob<string>('./mcp-brands/*.{svg,png}', { query: '?inline', import: 'default', eager: true });

export const BRAND_MARKS: Record<string, string> = Object.fromEntries(
  Object.entries(files).map(([path, url]) => [path.replace(/^.*\/([^/]+)\.(?:svg|png)$/, '$1'), url]),
);
