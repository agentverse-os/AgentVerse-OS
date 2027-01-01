// The installation's list of MCP servers (the Agents service's mcpreg.rs): one list for every workspace, a server says
// which engines get it and in which workspaces it is on. Secret values (header and variable values) never come back: a
// row is its name and whether a value is saved; in a request a row with a `value` replaces it, a row without keeps what
// is saved, a row left out is deleted.
import { own, type McpConnState } from './api';

export type McpKind = 'http' | 'sse' | 'stdio';
export type McpSign = 'brand' | 'engine' | 'none';
/** The engines a server may be given to (antigravity never gets servers) */
export const MCP_ENGINES = ['claude', 'codex', 'pi', 'omp', 'dsh'] as const;
export type McpEngine = (typeof MCP_ENGINES)[number];
export interface McpNamed { name: string; saved: boolean }
/** What came of a server in one workspace. `note` — with `ok`, in the service's own words: an engine there keeps a
 *  hand-made entry of the same name, so the platform did not lay its server into that engine */
export interface McpApply { state: 'ok' | 'failed' | 'pending' | 'stopped'; error?: string | null; at?: number | null; note?: string | null }
export interface McpHealthOne { status: 'ok' | 'auth' | 'fail' | 'unknown'; detail: string }
export interface McpCheck { at: number; workspaces: Record<string, McpHealthOne> }
export interface McpWsSet { later: boolean; on: string[] }
/** A change of where a server is on (a request): `on`, when present, replaces the set; then `remove`, then `add`; `later`
 *  only when present. The page sends only what the owner changed — never `on`, which would undo a workspace the service
 *  added meanwhile. */
export interface McpWsPatch { later?: boolean; on?: string[]; add?: string[]; remove?: string[] }
export interface McpServerRec {
  id: string; name: string; title: string; kind: McpKind;
  url: string; command: string; args: string[];
  headers: McpNamed[]; env: McpNamed[];
  sign: McpSign; sign_note: string | null;
  engines_off: string[]; workspaces: McpWsSet; catalog: string | null;
  created_at: number; updated_at: number;
  state: { connection?: McpConnState['state'] | null; apply?: Record<string, McpApply>; health?: McpCheck | null };
}
export interface McpPlatformRec { id: string; name: string; title: string; command: string; workspaces: string[] }
export interface McpServersAnswer { brand: { name: string; on: boolean }; servers: McpServerRec[]; platform: McpPlatformRec[]; workspaces: { name: string; running: boolean }[] }
/** A row of a request: `value` — a new value; none — keep the saved one */
export interface McpSecretRow { name: string; value?: string }
export interface McpServerBody { name?: string; title?: string; kind?: McpKind; url?: string; command?: string; args?: string[]; headers?: McpSecretRow[]; env?: McpSecretRow[]; sign?: McpSign; engines_off?: string[]; workspaces?: McpWsPatch; catalog?: string | null }
/** One server read from a paste. The values found in the text come back once, to be sent with the server (a row may come as
 *  a bare name too: the contract's table names that shape) */
export interface McpParsed { name: string; kind: McpKind; url: string; command: string; args: string[]; headers: (string | McpSecretRow)[]; env: (string | McpSecretRow)[]; taken: boolean }

const enc = encodeURIComponent;
export const mcpReg = {
  list: () => own<McpServersAnswer>('GET', '/mcp/servers'),
  create: (b: McpServerBody) => own<McpServerRec>('POST', '/mcp/servers', b),
  update: (id: string, b: McpServerBody) => own<McpServerRec>('PUT', `/mcp/servers/${enc(id)}`, b),
  remove: (id: string) => own<void>('DELETE', `/mcp/servers/${enc(id)}`),
  check: (id: string) => own<McpCheck>('POST', `/mcp/servers/${enc(id)}/check`, {}),
  checkAll: () => own<{ at: number; servers: Record<string, McpCheck> }>('POST', '/mcp/check', {}),
  parse: (text: string) => own<{ servers: McpParsed[] }>('POST', '/mcp/parse', { text }),
};

/** A row of a paste as a row of a request: a bare name has no value. */
export const secretRow = (r: string | McpSecretRow): McpSecretRow => (typeof r === 'string' ? { name: r } : r.value != null && r.value !== '' ? { name: r.name, value: r.value } : { name: r.name });

/** The words of a command line: quotes keep a word with spaces whole. */
export const splitArgs = (line: string): string[] => (line.match(/"[^"]*"|'[^']*'|\S+/g) || []).map((a) => a.replace(/^["']|["']$/g, ''));
/** …and back: a word with a space or a quote is quoted. */
export const joinArgs = (args: string[]): string => args.map((a) => (/[\s"']/.test(a) || a === '' ? `"${a.replace(/"/g, '\\"')}"` : a)).join(' ');

/** What a row shows under the title: the address without its scheme, or the command with its arguments. */
export const detailOf = (s: { kind: McpKind; url: string; command: string; args: string[] }): string => (s.kind === 'stdio' ? [s.command, ...s.args].filter(Boolean).join(' ') : s.url.replace(/^https?:\/\//, ''));

/** Two letters for a server without a catalog tile: the first letters of its two first words, else its first two letters. */
export function tileOf(title: string): string {
  const w = title.replace(/[^\p{L}\p{N}]+/gu, ' ').trim().split(' ').filter(Boolean);
  if (!w.length) return '··';
  return (w.length > 1 ? w[0][0] + w[1][0] : w[0].slice(0, 2)).replace(/^(.)(.?)$/, (_, a: string, b: string) => a.toUpperCase() + b.toLowerCase());
}

/** The worst of the workspaces' answers of the last check: fail, then a sign-in, then not known; ok — when all said ok. */
export function worstHealth(h: McpCheck | null | undefined, on: string[]): { status: McpHealthOne['status']; ws: string[]; detail: string } | null {
  if (!h) return null;
  const rows = Object.entries(h.workspaces).filter(([w]) => on.includes(w));
  if (!rows.length) return null;
  for (const status of ['fail', 'auth', 'unknown'] as const) {
    const bad = rows.filter(([, r]) => r.status === status);
    if (bad.length) return { status, ws: bad.map(([w]) => w), detail: bad.map(([w, r]) => `${w}: ${r.detail}`).join('\n') };
  }
  return { status: 'ok', ws: [], detail: rows.map(([w, r]) => `${w}: ${r.detail}`).join('\n') };
}
