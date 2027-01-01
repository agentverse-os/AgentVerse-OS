// The catalog of "Add an MCP server" ("Settings → MCP servers"; it took the place of mcpPresets.ts). Data, not code paths:
// a new service is one more entry here. The addresses are the services' own public ones; the lines that say what a server
// does are ours (i18n `mcc.<id>`). No vendor logos: a tile of two letters stands in for one.
//
// `sign` — how the server is reached: `brand` — it signs in with OAuth, and the installation asks for its own identity
// first (the service registers "AgentVerse OS" with it); `key` — it takes a key in a header, which the owner gives in "Own
// server"; `none` — it needs no sign-in at all.
//
// `connector` — the native claude.ai connector to the same service, which Claude Code may have in a workspace too and
// which signs as "Claude". Claude Code exposes a claude.ai connector as the MCP server "claude.ai <Name>" and its tools as
// `mcp__claude_ai_<Name>__<tool>` (the server name with every character outside [A-Za-z0-9_-] turned into `_`); a
// permission rule `mcp__<server>` covers all tools of that server.

export type CatalogSign = 'brand' | 'key' | 'none';
export type CatalogCat = 'code' | 'watch' | 'docs' | 'more';

export interface CatalogEntry {
  id: string;
  /** the service's own name; `titleKey` — an i18n key where the name is words (Atlassian's two products) */
  title: string;
  titleKey?: string;
  tile: string;
  url: string;
  sign: CatalogSign;
  cat: CatalogCat;
  /** the header a `key` server takes its key in */
  header?: string;
  connector?: { name: string; rule: string };
}

export const CATALOG_CATS: CatalogCat[] = ['code', 'watch', 'docs', 'more'];

export const MCP_CATALOG: CatalogEntry[] = [
  { id: 'github', title: 'GitHub', tile: 'GH', url: 'https://api.githubcopilot.com/mcp/', sign: 'key', cat: 'code', header: 'Authorization' },
  { id: 'vercel', title: 'Vercel', tile: 'Ve', url: 'https://mcp.vercel.com', sign: 'brand', cat: 'code' },
  { id: 'cloudflare', title: 'Cloudflare', tile: 'Cf', url: 'https://mcp.cloudflare.com/mcp', sign: 'brand', cat: 'code' },
  { id: 'supabase', title: 'Supabase', tile: 'Su', url: 'https://mcp.supabase.com/mcp', sign: 'brand', cat: 'code' },
  { id: 'neon', title: 'Neon', tile: 'Ne', url: 'https://mcp.neon.tech/mcp', sign: 'brand', cat: 'code' },
  { id: 'netlify', title: 'Netlify', tile: 'Nt', url: 'https://mcp.netlify.com/mcp', sign: 'brand', cat: 'code' },
  { id: 'context7', title: 'Context7', tile: 'C7', url: 'https://mcp.context7.com/mcp', sign: 'none', cat: 'code' },
  { id: 'sentry', title: 'Sentry', tile: 'Se', url: 'https://mcp.sentry.dev/mcp', sign: 'brand', cat: 'watch' },
  { id: 'posthog', title: 'PostHog', tile: 'PH', url: 'https://mcp.posthog.com/mcp', sign: 'brand', cat: 'watch' },
  { id: 'linear', title: 'Linear', tile: 'Li', url: 'https://mcp.linear.app/mcp', sign: 'brand', cat: 'docs' },
  { id: 'atlassian', title: 'Jira & Confluence', titleKey: 'mcpb.presetAtlassian', tile: 'Ji', url: 'https://mcp.atlassian.com/v2/mcp', sign: 'brand', cat: 'docs', connector: { name: 'Atlassian', rule: 'mcp__claude_ai_Atlassian' } },
  { id: 'notion', title: 'Notion', tile: 'No', url: 'https://mcp.notion.com/mcp', sign: 'brand', cat: 'docs' },
  { id: 'clickup', title: 'ClickUp', tile: 'CU', url: 'https://mcp.clickup.com/mcp', sign: 'brand', cat: 'docs' },
  { id: 'airtable', title: 'Airtable', tile: 'At', url: 'https://mcp.airtable.com/mcp', sign: 'brand', cat: 'docs' },
  { id: 'todoist', title: 'Todoist', tile: 'Td', url: 'https://ai.todoist.net/mcp', sign: 'brand', cat: 'docs' },
  { id: 'zapier', title: 'Zapier', tile: 'Za', url: 'https://mcp.zapier.com/api/v1/connect', sign: 'brand', cat: 'more' },
  { id: 'stripe', title: 'Stripe', tile: 'St', url: 'https://mcp.stripe.com', sign: 'brand', cat: 'more' },
  { id: 'granola', title: 'Granola', tile: 'Gr', url: 'https://mcp.granola.ai/mcp', sign: 'brand', cat: 'more' },
];

const hostOf = (url: string) => { try { return new URL(url).host.toLowerCase(); } catch { return ''; } };

/** The catalog entry a server belongs to: by the entry it was made from, else by the host of its address (a native
 *  connector applies whatever the path). */
export function catalogFor(server: { catalog?: string | null; url?: string }): CatalogEntry | undefined {
  const byId = server.catalog ? MCP_CATALOG.find((c) => c.id === server.catalog) : undefined;
  if (byId) return byId;
  const host = server.url ? hostOf(server.url) : '';
  return host ? MCP_CATALOG.find((c) => hostOf(c.url) === host) : undefined;
}
