// The types mirror the cloudd utoipa schemas (/api/openapi.json). By hand for now; generation — once the schema
// stabilizes.
import { i18n, LANG_HEADER, t } from './i18n.svelte';
import { forgetOwnerData } from './ownerData';
export type Runtime = 'incus' | 'incus-nesting' | 'incus-vm';
export interface WorkspaceSpec { runtime: Runtime; cpu: number; memory: string | number; home: string | number; image?: string | null }
export interface ProjectSpec { schema: number; project: string; workspace: WorkspaceSpec; agents: string[]; capabilities: string[]; description?: string | null }  // description — the owner's note, the core only stores it
export interface Grant { project: string; capability: string; app: string; granted_at: string }
export interface AgentdHealth { version: string; protocol: number; uptime_s: number; ptys: number; ptys_alive: number; user?: string | null; cgroup?: string | null; auth: boolean }
export interface AgentSessionBrief { id: string; title: string; agent: string; status: string; alive: boolean; pending: number; last_text?: string | null; cost_usd: number }
export interface AgentsSummary { total: number; working: number; waiting: number; sessions: AgentSessionBrief[]; updated_at: number }
export interface UsageTotals { cost_usd: number; input: number; output: number; cache_read: number; cache_create: number; turns: number }
export interface UsageBucket extends UsageTotals { key: string }
export interface UsageSummary { since_ts: number; total: UsageTotals; by_project: UsageBucket[]; by_model: UsageBucket[]; by_day: UsageBucket[] }
export interface Account { id: string; provider: string; kind: string; label: string; created_at: string; env_keys: string[]; files: string[]; imported_from?: string | null }
export interface SessionUsage { input: number; output: number; cache_read: number; cache_create: number; cost_usd: number; turns: number }
export interface SessionInfo { id: string; agent: string; cwd: string; title: string; created_at: number; provider_session_id?: string | null; model?: string | null; permission_mode?: string | null; account?: string | null; status: 'starting' | 'idle' | 'working' | 'waiting' | 'exited' | 'error'; alive: boolean; last_seq: number; pending: number; usage: SessionUsage; last_text?: string | null }
export type SessionEvent = { seq: number; ts: number; kind: string } & Record<string, any>;
export interface PtyInfo { id: string; title: string; cwd: string; cmd: string[]; cols: number; rows: number; pid?: number | null; alive: boolean; exit_code?: number | null; created_at: number; clients: number; session?: string | null }
export interface FsEntry { name: string; kind: 'dir' | 'file'; link: boolean; size: number; mtime: number; mode: number }
export interface FsList { path: string; home: string; entries: FsEntry[] }
export interface GitEntry { path: string; x: string; y: string; staged: boolean; unstaged: boolean; kind: 'changed' | 'renamed' | 'unmerged' | 'untracked' | 'ignored' }
export interface GitStatus { repo: boolean; cwd: string; reason?: string; head?: string; upstream?: string | null; ahead?: number; behind?: number; entries?: GitEntry[] }
export interface GitCommit { hash: string; short: string; author: string; ts: number; subject: string }
export interface ComponentHealth { name: string; status: string; detail?: string | null }
export interface WorkspaceApp { slug: string; display_name: string; url: string; health: string }
/** Memory of a running workspace as the watch of the core sees it: bytes, PSI in percent, `ok | tight | stalled` */
export interface WsMemory { used: number; limit: number; anon: number; full10: number; full60: number; state: string; action: string }
export interface WorkspaceView { id: string; name: string; status: string; agent_status?: string | null; instance?: string | null; ip?: string | null; apps: WorkspaceApp[]; url: string; memory?: WsMemory | null }
export interface ProjectView { name: string; spec: ProjectSpec; network: string; subnet: string; gate: ComponentHealth; workspace?: WorkspaceView | null; grants: Grant[]; missing_capabilities: string[]; grant_env: Record<string, string[]>; available_capabilities: string[]; providers?: Record<string, string[]>; agents?: AgentsSummary | null; net?: ProjectNet | null }
/** What the project tried past the rules of the workspace network: counted only (`report`) or refused (`enforce`). Different
 *  attempts, each once an hour; `full` — there were more than could be counted. `trial_until` — the mode is only tried, till then. */
export interface ProjectNet { mode: 'enforce' | 'report' | 'off'; counts: { tailnet: number; private: number; port: number; gate: number; spoof?: number; full?: boolean }; trial_until?: string | null }
export interface RouteSpec { mode: 'path' | 'port' | 'host'; prefix?: string | null; port?: number | null; open: 'iframe' | 'newtab' }
/** Manifest/recommendation text translations by UI language (store-utils: descOf, reasonOf). */
export interface I18nText { description?: string | null; reason?: string | null; /** every other text of the manifest: the English one — its translation */ texts?: Record<string, string> }
export interface AppManifest { name: string; title?: string | null; description?: string | null; i18n?: Record<string, I18nText>; icon?: string | null; type: 'app' | 'system' | 'external'; external?: { url_env: string; key_env?: string | null; check_path?: string | null } | null; provides: string[]; requires: string[]; route: RouteSpec; endpoint: { service: string; port: number }; origin: string; upstream?: { source?: string; author?: string; version?: string; categories?: string[]; tags?: string[]; website?: string; release_notes?: string; template?: string } | null; settings: AppSetting[]; env: Record<string, string | { generate: string }>; login: LoginSpec; recommended?: { rank: number; reason: string; i18n?: Record<string, I18nText> } | null; host_docker_socket: boolean; notes: string[]; gallery: string[]; readme?: string | null; website?: string | null; tags: string[] }
export interface LoginSpec { mode: 'generated' | 'default' | 'app' | 'none' | 'external'; user?: string | null; password?: string | null; path?: string | null; note?: string | null }
export interface AppSetting { env: string; type: string; label?: string | null; hint?: string | null; required?: boolean; options?: { label: string; value: string }[] | null }
/** Host-access passport: one thing the app's effective compose asks beyond an ordinary container. `key` — what the owner
 *  accepts (`code` or `code:detail`); `detail` — foreign text (a path, a capability, a device). */
export type HostAccessLevel = 'danger' | 'warn' | 'info';
export interface HostAccessItem { key: string; code: string; level: HostAccessLevel; service?: string | null; detail?: string | null }
/** What an app that reads Docker may see: `read` through the core's broker, `full` — the raw socket (accepted as `docker_socket`). */
export type DockerScope = 'own' | 'apps' | 'all';
/** `endpoint` — the address the app talks to (`unix:///run/cloudos-docker/docker.sock`), for apps where it is typed by hand. */
export interface DockerAccess { mode: 'read' | 'full'; scope: DockerScope; legacy_proxy: boolean; endpoint?: string | null }
/** The fields are absent on an older core: the UI then looks as before. */
export interface AppView { name: string; manifest: AppManifest; installed: boolean; port?: number | null; url?: string | null; state?: string | null; granted_to: string[]; settings_values: Record<string, string>; links_to: string[]; links_from: string[]; shared_net: boolean; internal_url?: string | null; link_env: Record<string, string>; has_note: boolean; host_access?: HostAccessItem[]; host_access_accepted?: string[]; host_access_legacy?: boolean; docker_access?: DockerAccess | null; catalog_broken?: boolean }
/** What is open on the host (the exposure report): `text` — a plain sentence of the core, `subject`/`detail` — foreign text. */
export interface ExposureFinding { code: string; level: HostAccessLevel; subject: string; detail?: string | null; text: string }
export interface Exposure { checked_at: string; findings: ExposureFinding[] }
export interface SystemStatus { edge_host: string; login?: 'required'; edge_alt_hosts?: string[]; coder_url: string; coder_user?: string; coder_password_set?: boolean; components: ComponentHealth[]; version: string; build?: string; setup_done?: boolean; update_available?: boolean; app_updates?: number; exposure?: { danger: number; warn: number } | null }
// first-run wizard (setup.rs)
export interface TailscaleInfo { installed: boolean; state: string; auth_url?: string | null; dns_name?: string | null; ips: string[]; tailnet?: string | null; magic_dns: boolean; https_certs: boolean; cert_domains: string[]; health: string[]; version?: string | null; error?: string | null }
export interface EdgeInfo { host: string; alt_hosts: string[]; tls_internal: boolean; matches_tailscale: boolean; reachable: boolean; dns_ok?: boolean | null; cert_ok?: boolean | null; error?: string | null; checked_at: string }
export interface SetupState { done: boolean; tailscale: TailscaleInfo; edge: EdgeInfo; projects: number; apps_installed: number; backups_enabled: boolean; coder_ok: boolean; suggested_host?: string | null; tailscale_admin_url: string; version: string }
export interface SwitchResult { host: string; url: string; alt_hosts: string[]; restart_in_s: number }
// updates (updates.rs)
export interface ReleaseInfo { version: string; published?: string | null; notes?: string | null; url?: string | null; sha256?: string | null; size?: number | null }
export interface PackageInfo { file: string; version: string; build?: string | null; arch?: string | null; size: number; sha256: string; store_apps: string[]; notes?: string | null; added_at: string; relation: 'newer' | 'same' | 'older'; arch_ok: boolean }
export interface SystemUpdateInfo { version: string; build: string; arch: string; binary: string; channel_url?: string | null; latest?: ReleaseInfo | null; available: boolean; check_error?: string | null; checked_at?: string | null; packages: PackageInfo[]; can_rollback: boolean; prev_version?: string | null; last_applied?: Record<string, unknown> | null }
export interface AppUpdateInfo { name: string; title: string; origin: string; installed_version?: string | null; catalog_version?: string | null; in_catalog: boolean; version_changed: boolean; compose_changed: boolean; floating_tags: string[]; has_update: boolean; state?: string | null; installed_at: string; updated_at?: string | null }
export interface ComponentContainer { name: string; image: string; image_id: string; state: string; created?: string | null }
export interface ComponentInfo { project: string; title: string; containers: ComponentContainer[]; config_files: string[]; working_dir?: string | null; env_file?: string | null; updatable: boolean; note?: string | null }
export interface UpdatesView { system: SystemUpdateInfo; apps: AppUpdateInfo[]; components: ComponentInfo[]; catalog: { importing: boolean; manifests: number; last_import?: Record<string, unknown> | null } }
export interface Event { at: string; kind: string; subject: string; message: string }
/** /api/monitor — the collector of the core (monitor.rs): the host, mount points, ZFS pools (once a minute), containers and workspaces */
export interface MonDisk { mount: string; total: number; avail: number; fs: string }
export interface MonPool { name: string; size: number; alloc: number; free: number; capacity: number; health: string; datasets: { name: string; used: number }[] }
export interface MonitorSnapshot {
  host: { at: string; cpu_pct: number; mem_used: number; mem_total: number; load1: number; load5: number; load15: number; uptime_s: number };
  disks: MonDisk[]; pools?: MonPool[]; pool_full_pct?: number; pool_critical_pct?: number;
  containers: { name: string; app?: string | null; cpu_pct: number; mem_used: number; mem_limit: number; state: string }[];
  instances: { name: string; cpu_pct: number; mem_used: number }[];
  history_cpu: number[]; history_mem: number[]; cores: number;
}
/** An owner's server with agentd outside the workspaces. agentd_version — the build fingerprint of agentd on the server, core_agentd_version — of the one embedded in the core; install — the install command, only in the answer to creation or to a re-issued code. */
/** Memory guard: the watch over workspaces that stall at their memory limit. */
export interface PressureConfig { enabled: boolean; action: 'kill' | 'notify'; full_pct: number; hold_secs: number; tight_pct: number; long_turn_hours: number; projects: Record<string, { action?: string; full_pct?: number; hold_secs?: number; long_turn_hours?: number }> }
export interface HostView { name: string; note: string; addr: string; port: number; user: string; home: string; arch: string; os: string; hostname: string; agentd_version: string; status: 'new' | 'registered' | 'online' | 'offline' | 'disabled'; created_at: string; registered_at?: string | null; last_seen?: string | null; last_error?: string | null; core_agentd_version: string; disabled: boolean; uninstall: string; llm_url?: string | null; llm: string | null; install?: string }

/** No answer from the core — or a refusal that says the core could not be asked whether this browser may in (503
 *  `login_unknown` / `login_unchecked`, the "Agents" service's words): then `message` is those words. */
export class OfflineError extends Error { constructor(message?: string) { super(message || t('api.offline')); } }

// ---- the panel login: a refusal for want of a session sends the Desktop to the login page, once ----
/** The key the Desktop, "Agents" and the login page share (cloudd/login/app.js `arrived` clears it): when an app last sent
 *  this tab to the login page. */
const LOGIN_SENT_KEY = 'cloudos.login.sent';
/** A Desktop the login page sent back at once (it saw a session) and that is refused again within this time does not go
 *  there again: the bounce is not run for ever — the refusal is shown as an error instead. */
const LOGIN_LOOP_MS = 15_000;
let loginSent = false;
/** The gate's refusal for want of a session: 401 with `error: "login_required"`. */
function isLoginRequired(status: number, body: unknown): boolean {
  return status === 401 && !!body && typeof body === 'object' && (body as { error?: unknown }).error === 'login_required';
}
/** 503 `login_unknown` / `login_unchecked` (in `code` or `error`): nobody could ask the core — no connection, not a missing
 *  session. */
function isLoginUnknown(status: number, body: unknown): boolean {
  if (status !== 503 || !body || typeof body !== 'object') return false;
  const b = body as { code?: unknown; error?: unknown };
  return [b.code, b.error].some((v) => v === 'login_unknown' || v === 'login_unchecked');
}
const errorOf = (body: unknown) => (body && typeof body === 'object' && typeof (body as { error?: unknown }).error === 'string' ? (body as { error: string }).error : '');
/** Sends this tab to the login page, which brings it back here (`next`): once, however many requests were refused together.
 *  What the apps keep of the owner's data on the device goes first (ownerData.ts: the session ended or the device was
 *  disabled). False — it does not go (a bounce is suspected, `LOGIN_LOOP_MS`). */
export function toLoginPage(): boolean {
  if (loginSent) return true;
  if (typeof location === 'undefined') return false;
  try {
    const at = Number(sessionStorage.getItem(LOGIN_SENT_KEY) || 0);
    if (at && Date.now() >= at && Date.now() - at < LOGIN_LOOP_MS) return false;
    sessionStorage.setItem(LOGIN_SENT_KEY, String(Date.now()));
  } catch {}
  loginSent = true;
  const to = '/login?next=' + encodeURIComponent(location.pathname + location.search);
  void forgetOwnerData().finally(() => location.assign(to));
  return true;
}
/** What a refused request gives its caller while the tab goes to the login page: nothing, ever — no error flashes on the way. */
const away = <T>() => new Promise<T>(() => {});
/** A raw `fetch` answer that is not ok, before its own handling: the login's refusal sends the tab to the login page and never
 *  settles; nobody able to ask the core is "no connection" (`OfflineError`). Anything else — back to the caller. */
async function loginGate(r: Response): Promise<void> {
  if (r.status !== 401 && r.status !== 503) return;
  let body: unknown = null;
  try { body = await r.clone().json(); } catch { return; }
  if (isLoginRequired(r.status, body) && toLoginPage()) return away<void>();
  if (isLoginUnknown(r.status, body)) throw new OfflineError(errorOf(body));
}
let socketProbeAt = 0;
/** A socket that had been open closed, and a reconnect failed before it opened: a browser does not tell why a handshake was
 *  refused, so the Desktop asks the core's login state (public) — enforced and no session here: the login page, like any
 *  other refusal. At most once in ten seconds. */
export function socketRefused(): void {
  const now = Date.now();
  if (loginSent || now - socketProbeAt < 10_000) return;
  socketProbeAt = now;
  void call<{ mode?: unknown; logged_in?: unknown }>('GET', '/auth/state', undefined, { retries: 0, timeoutMs: 8000 }).then((s) => { if (s && s.mode === 'enforce' && s.logged_in === false) toLoginPage(); }).catch(() => {});
}
/** A non-2xx answer of the core: the message is the core's `error` (as before — callers that show `e.message` are unchanged),
 *  plus the HTTP status and the core's `code`, when it sent one. */
export class ApiError extends Error {
  constructor(message: string, readonly status: number, readonly code?: string) { super(message); }
}
/** 409 `host_access_required`: a call that deploys was refused because the app asks for host access the owner has not
 *  accepted; `missing` — what to ask about (consent.svelte.ts asks and repeats the call). */
export class HostAccessError extends ApiError {
  /** `app` — the app the core asks about (the one of the request, when an older core does not name it). */
  constructor(message: string, status: number, readonly missing: HostAccessItem[], readonly app?: string) { super(message, status, 'host_access_required'); }
}
/** The error of a non-2xx answer; a `host_access_required` refusal whose `missing` is not a list of items is an ordinary
 *  error (nothing to ask about). */
function apiError(status: number, text: string): ApiError {
  let msg = text; let body: { error?: unknown; code?: unknown; missing?: unknown; app?: unknown } | null = null;
  try { const j = JSON.parse(text); if (j && typeof j === 'object') { body = j; if (typeof j.error === 'string') msg = j.error; } } catch {}
  msg = msg || `HTTP ${status}`;
  const code = typeof body?.code === 'string' ? body.code : undefined;
  if (code === 'host_access_required' && Array.isArray(body?.missing)) {
    const missing = (body.missing as unknown[]).filter((m): m is HostAccessItem => !!m && typeof m === 'object' && typeof (m as HostAccessItem).key === 'string' && typeof (m as HostAccessItem).code === 'string');
    if (missing.length) return new HostAccessError(msg, status, missing, typeof body.app === 'string' && body.app ? body.app : undefined);
  }
  return new ApiError(msg, status, code);
}
/** The app refused to send a request whose path a workspace could have bent (guardUrl) */
export class BadPathError extends Error { constructor() { super(t('api.badPath')); } }
/** The second line against a workspace's ids in request paths (path 3): the browser folds `.` and `..` segments, so a
 *  conversation id `../../../projects/x?` turns "Stop" into `DELETE /api/projects/x`. The path before `?` is decoded once and
 *  refused when a segment is `.` or `..`, or when it holds a backslash, a control character, a `?` or `#` of its own, or an
 *  encoded slash or backslash (encoded twice too). Every URL built from pieces for a request, a socket, a link or a picture
 *  passes here; the URL comes back unchanged. The same rule as agents/ui api.ts. */
export function guardUrl(url: string): string {
  const raw = url.replace(/^[a-z][a-z\d+.-]*:\/\/[^/?#]*/i, '').split('?', 1)[0];
  let path: string;
  try { path = decodeURIComponent(raw); } catch { throw new BadPathError(); }
  if (raw.includes('#') || /%(2f|5c)/i.test(raw) || /[\\?#\u0000-\u001f\u007f]|%(2f|5c|2e)/i.test(path) || path.split('/').some(s => s === '.' || s === '..')) throw new BadPathError();
  return url;
}
/** An id a workspace reports (a conversation, a terminal) is taken only when it is plain: 1–120 ASCII letters, digits and
 *  `-_.:`, not `.`, without `..` — the service's `plain_id` (agents/src/ids.rs) */
export const plainId = (id: unknown): id is string => typeof id === 'string' && id.length > 0 && id.length <= 120 && id !== '.' && /^[A-Za-z0-9._:-]+$/.test(id) && !id.includes('..');
/** A workspace's list of conversations or terminals, without the entries whose id is not plain */
const plainOnly = <T extends { id: string }>(list: T[]): T[] => (Array.isArray(list) ? list.filter(x => plainId(x?.id)) : []);

/** timeoutMs — the per-attempt limit (a hung request counts as a network error), retries — how many times to retry a GET (3 by default). */
async function call<T>(method: string, path: string, body?: unknown, opts: { timeoutMs?: number; retries?: number; headers?: Record<string, string> } = {}): Promise<T> {
  let r: Response | undefined;
  const url = guardUrl(`/api${path}`);
  const retries = method === 'GET' ? (opts.retries ?? 3) : 0;
  // a GET is safe to retry: the browser on the same host drops requests when docker networks change (ERR_NETWORK_CHANGED), the mobile
  // network flickers
  for (let attempt = 0; ; attempt++) {
    const ctl = opts.timeoutMs ? new AbortController() : undefined;
    const timer = ctl ? setTimeout(() => ctl.abort(), opts.timeoutMs) : undefined;
    try {
      r = await fetch(url, { method, headers: { [LANG_HEADER]: i18n.lang, ...(body ? { 'Content-Type': 'application/json' } : {}), ...(opts.headers ?? {}) }, body: body ? JSON.stringify(body) : undefined, cache: 'no-store', signal: ctl?.signal });
      break;
    } catch {
      if (attempt >= retries) throw new OfflineError();
      await new Promise(res => setTimeout(res, 1200 * (attempt + 1)));
    } finally { if (timer) clearTimeout(timer); }
  }
  if (!r) throw new OfflineError();
  if (r.status === 204) return undefined as T;
  const text = await r.text();
  if (!r.ok) {
    // the panel login: no session — to the login page; nobody able to ask the core — no connection
    let parsed: unknown = null; try { parsed = JSON.parse(text); } catch {}
    if (isLoginRequired(r.status, parsed) && toLoginPage()) return away<T>();
    if (isLoginUnknown(r.status, parsed)) throw new OfflineError(errorOf(parsed));
    throw apiError(r.status, text);
  }
  try { return JSON.parse(text) as T; } catch { return text as T; }
}

export const api = {
  // presence header: the core pushes to the phone only if there was no visible Desktop tab for a minute and a
  // half
  status: async () => {
    const s = await call<SystemStatus>('GET', '/status', undefined, { timeoutMs: 6000, retries: 1, headers: { 'X-Desktop-Presence': typeof document !== 'undefined' && document.visibilityState === 'visible' ? 'visible' : 'hidden' } });  // connectivity poll: short, so the next poll does not wait for a hung one
    // the route is public: with the login enforced the core tells a browser without a session only its version and
    // `login: "required"` — this Desktop has no session any more: to the login page
    if (s && (s as { login?: unknown }).login === 'required' && toLoginPage()) return away<SystemStatus>();
    return s;
  },
  coderCredentials: () => call<{ url: string; user: string; password: string }>('GET', '/system/credentials/coder/reveal'),
  repair: (name: string) => call<string[]>('POST', `/apps/${name}/repair`),
  // first-run wizard
  setup: () => call<SetupState>('GET', '/setup'),
  setupLogin: () => call<TailscaleInfo>('POST', '/setup/tailscale/login'),
  setupSwitchHost: (host: string) => call<SwitchResult>('POST', '/setup/edge-host', { host }),
  setupDone: (done: boolean) => call<SetupState>('PUT', '/setup/done', { done }),
  // updates
  updates: () => call<UpdatesView>('GET', '/updates'),
  updatesCheck: () => call<SystemUpdateInfo>('POST', '/updates/check'),
  updatesChannel: (url: string) => call<SystemUpdateInfo>('PUT', '/updates/channel', { url }),
  updatesDownload: () => call<PackageInfo>('POST', '/updates/download'),
  updatesApply: (file: string) => call<{ from: string; to: string; restart_in_s: number; store_apps: number }>('POST', '/updates/apply', { file }),
  updatesRollback: () => call<{ ok: boolean }>('POST', '/updates/rollback'),
  updatesDeletePackage: (file: string) => call<{ ok: boolean }>('DELETE', `/updates/packages/${encodeURIComponent(file)}`),
  updatesCatalog: (source = 'all') => call<{ started: boolean }>('POST', '/updates/catalog', { source }),
  updateApp: (name: string) => call<AppView>('POST', `/apps/${name}/update`),
  updateComponent: (project: string) => call<{ project: string; changed: string[]; log: string }>('POST', `/updates/components/${encodeURIComponent(project)}`),
  /** Update package as a file (tar.gz): the request body is the
   *  file itself. */
  updatesUpload: async (f: File): Promise<PackageInfo> => {
    const r = await fetch(`/api/updates/upload?name=${encodeURIComponent(f.name)}`, { method: 'POST', body: f });
    if (!r.ok) await loginGate(r);
    const text = await r.text();
    if (!r.ok) { let msg = text; try { msg = JSON.parse(text).error ?? text; } catch {} throw new Error(msg || `HTTP ${r.status}`); }
    return JSON.parse(text) as PackageInfo;
  },
  backups: () => call<BackupStatus>('GET', '/backups'),
  setBackups: (c: BackupConfig) => call<BackupConfig>('PUT', '/backups', c),
  backupSnapshot: () => call<Record<string, unknown>>('POST', '/backups/snapshot'),
  backupRun: () => call<Record<string, unknown>>('POST', '/backups/run'),
  appSnapshots: (name: string) => call<RestorePoint[]>('GET', `/apps/${name}/snapshots`),
  appRestore: (name: string, snap: string) => call<AppView>('POST', `/apps/${name}/restore/${encodeURIComponent(snap)}`),
  events: () => call<Event[]>('GET', '/events'),
  monitor: () => call<MonitorSnapshot>('GET', '/monitor', undefined, { timeoutMs: 6000 }),
  // owner's servers: records, a one-time install code, a probe of /v1/health, agentd update on the server
  pressure: () => call<PressureConfig>('GET', '/system/pressure'),
  /** A partial update: top-level keys replace the current ones, `projects` entries are upserted, `null` removes one. */
  pressurePut: (patch: Record<string, unknown>) => call<PressureConfig>('PUT', '/system/pressure', patch),
  hosts: () => call<HostView[]>('GET', '/hosts'),
  hostAdd: (name: string, note = '') => call<HostView>('POST', '/hosts', { name, note }),
  hostRemove: (name: string) => call<void>('DELETE', `/hosts/${encodeURIComponent(name)}`),
  hostEdit: (name: string, patch: { enabled?: boolean; note?: string; llm_url?: string }) => call<HostView>('PATCH', `/hosts/${encodeURIComponent(name)}`, patch),
  hostCode: (name: string) => call<HostView>('POST', `/hosts/${encodeURIComponent(name)}/code`),
  hostProbe: (name: string) => call<HostView>('POST', `/hosts/${encodeURIComponent(name)}/probe`),
  hostUpdate: (name: string) => call<Record<string, unknown>>('POST', `/hosts/${encodeURIComponent(name)}/update`),
  projects: () => call<ProjectView[]>('GET', '/projects'),
  // Agent Runtime: workspace terminals via cloudos-agentd; the stream is the ptyWsUrl WebSocket
  agentd: (name: string) => call<AgentdHealth>('GET', `/projects/${name}/agentd`),
  ptys: async (name: string) => plainOnly(await call<PtyInfo[]>('GET', `/projects/${name}/ptys`)),
  ptyCreate: (name: string, body: { cmd?: string[]; cwd?: string; cols?: number; rows?: number; title?: string; session?: string }) => call<PtyInfo>('POST', `/projects/${name}/ptys`, body),
  // workspace files and git (the Files and Git renderings of the session card) —
  // via agentd
  fsList: (name: string, path: string) => call<FsList>('GET', `/projects/${name}/fs?path=${encodeURIComponent(path)}`),
  fsFileUrl: (name: string, path: string, download = false) => guardUrl(`/api/projects/${encodeURIComponent(name)}/fs/file?path=${encodeURIComponent(path)}${download ? '&download=1' : ''}`),
  fsReadText: async (name: string, path: string) => { const r = await fetch(api.fsFileUrl(name, path)); if (!r.ok) await loginGate(r); if (!r.ok) throw new Error((await r.json().catch(() => ({})))?.error ?? `HTTP ${r.status}`); return r.text(); },
  fsWrite: async (name: string, path: string, body: Blob | string) => { const r = await fetch(guardUrl(`/api/projects/${name}/fs/file?path=${encodeURIComponent(path)}`), { method: 'PUT', body }); if (!r.ok) await loginGate(r); if (!r.ok) throw new Error((await r.json().catch(() => ({})))?.error ?? `HTTP ${r.status}`); return r.json() as Promise<{ path: string; size: number }>; },
  fsMkdir: (name: string, path: string) => call<{ path: string }>('POST', `/projects/${name}/fs/mkdir`, { path }),
  fsRename: (name: string, from: string, to: string) => call<{ path: string }>('POST', `/projects/${name}/fs/rename`, { from, to }),
  fsDelete: (name: string, path: string, recursive = false) => call<void>('DELETE', `/projects/${name}/fs?path=${encodeURIComponent(path)}&recursive=${recursive}`),
  gitStatus: (name: string, cwd: string) => call<GitStatus>('GET', `/projects/${name}/git/status?cwd=${encodeURIComponent(cwd)}`),
  gitDiff: (name: string, cwd: string, path?: string, staged = false, untracked = false) => call<{ diff: string; truncated: boolean }>('GET', `/projects/${name}/git/diff?cwd=${encodeURIComponent(cwd)}${path ? `&path=${encodeURIComponent(path)}` : ''}&staged=${staged}&untracked=${untracked}`),
  gitLog: (name: string, cwd: string, n = 30) => call<{ entries: GitCommit[] }>('GET', `/projects/${name}/git/log?cwd=${encodeURIComponent(cwd)}&n=${n}`),
  // a terminal id the adapter answered with (ptyCreate) goes into the path as one encoded segment
  ptyKill: (name: string, id: string) => call<void>('DELETE', `/projects/${name}/ptys/${encodeURIComponent(id)}`),
  ptyWsUrl: (name: string, id: string) => guardUrl(`${location.origin.replace(/^http/, 'ws')}/api/projects/${encodeURIComponent(name)}/ptys/${encodeURIComponent(id)}/ws`),
  // agent sessions (Chat): the journal over the sessionWsUrl WebSocket, input and
  // answers — HTTP
  sessions: async (name: string) => plainOnly(await call<SessionInfo[]>('GET', `/projects/${name}/sessions`)),
  sessionCreate: (name: string, body: { agent?: string; cwd?: string; title?: string; resume?: string; model?: string; permission_mode?: string }) => call<SessionInfo>('POST', `/projects/${name}/sessions`, body),
  sessionGet: (name: string, id: string) => call<{ info: SessionInfo; pending: unknown[] }>('GET', `/projects/${name}/sessions/${id}`),
  sessionEvents: (name: string, id: string, since = 0) => call<SessionEvent[]>('GET', `/projects/${name}/sessions/${id}/events?since=${since}&limit=5000`),
  sessionPrompt: (name: string, id: string, content: unknown) => call<SessionEvent>('POST', `/projects/${name}/sessions/${id}/prompt`, { content }),
  sessionPermission: (name: string, id: string, body: { request_id: string; behavior: 'allow' | 'deny'; updated_input?: unknown; message?: string; answers?: unknown; remember?: boolean }) => call<SessionEvent>('POST', `/projects/${name}/sessions/${id}/permission`, body),
  sessionInterrupt: (name: string, id: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/interrupt`, {}),
  sessionMode: (name: string, id: string, mode: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/mode`, { mode }),
  sessionModel: (name: string, id: string, model: string | null) => call<unknown>('POST', `/projects/${name}/sessions/${id}/model`, { model }),
  sessionDelete: (name: string, id: string) => call<void>('DELETE', `/projects/${name}/sessions/${id}`),
  sessionWsUrl: (name: string, id: string, since = 0) => guardUrl(`${location.origin.replace(/^http/, 'ws')}/api/projects/${encodeURIComponent(name)}/sessions/${encodeURIComponent(id)}/ws?since=${since}`),
  usage: (name: string, since = 0) => call<Record<string, unknown>[]>('GET', `/projects/${name}/usage?since=${since}`),
  usageSummary: (days = 30) => call<UsageSummary>('GET', `/usage?days=${days}`),
  // agent accounts: registry, sign-in import from the workspace, the project default account, session
  // reassignment
  accounts: () => call<{ accounts: Account[]; defaults: Record<string, string> }>('GET', '/accounts'),
  accountCreate: (body: { provider: string; kind: string; label: string; env?: Record<string, string>; files?: Record<string, string> }) => call<Account>('POST', '/accounts', body),
  accountImport: (body: { provider: string; project: string; label?: string }) => call<Account>('POST', '/accounts/import', body),
  accountDelete: (id: string) => call<void>('DELETE', `/accounts/${id}`),
  projectAccount: (name: string, account: string | null) => call<void>('PUT', `/projects/${name}/account`, { account }),
  sessionAccount: (name: string, id: string, account: string | null) => call<SessionInfo>('POST', `/projects/${name}/sessions/${id}/account`, { account }),
  agentsAll: () => call<{ away: boolean; presence_seen_ms: number; projects: Record<string, AgentsSummary> }>('GET', '/agents'),
  // subscription to core notifications from the phone: ntfy server, topic, user and password (the secret — only on
  // request). The "Agents" canvas layout — in the core, shared across all of the owner's devices
  agentsLayoutGet: () => call<{ cards?: { project: string; kind: 'pty' | 'session'; id: string; w: 1 | 2; h: 1 | 2 }[]; cols?: 0 | 1 | 2 | 3 } | null>('GET', '/agents/layout'),
  agentsLayoutPut: (layout: unknown) => call<void>('PUT', '/agents/layout', layout),
  agentsNotify: () => call<{ app: string | null; server: string | null; topic: string; user: string; password: string | null; token: string | null }>('GET', '/agents/notify'),
  applyProject: (spec: ProjectSpec) => call<ProjectView>('POST', '/projects', spec),
  deleteProject: (name: string) => call<void>('DELETE', `/projects/${name}`),
  wsStart: (name: string) => call<ProjectView>('POST', `/projects/${name}/workspace/start`),
  wsStop: (name: string) => call<ProjectView>('POST', `/projects/${name}/workspace/stop`),
  grant: (name: string, capability: string, app?: string) => call<ProjectView>('POST', `/projects/${name}/grants`, app ? { capability, app } : { capability }),  // app — which provider, if there are several
  revoke: (name: string, capability: string) => call<ProjectView>('DELETE', `/projects/${name}/grants/${capability}`),
  apps: () => call<AppView[]>('GET', '/apps'),
  install: (name: string) => call<AppView>('POST', `/apps/${name}/install`),
  app: (name: string) => call<AppView>('GET', `/apps/${name}`),
  /** The install is resilient to a connection drop: during deployment the core creates a docker network, and the browser on
   *  the same host may abort
   * the request (ERR_NETWORK_CHANGED). Then the request is retried (install is idempotent) and the status is awaited
   * by polling the card. */
  /** Stages of an app operation — from the core event feed (deploy started, stack running, health OK, route…). */
  stages: async (name: string, since: string): Promise<string[]> => {
    try { const ev = await call<{ at: string; subject: string; message: string }[]>('GET', '/events'); return ev.filter(e => e.subject === name && e.at > since).map(e => e.message).reverse(); } catch { return []; }
  },
  installWait: async (name: string, onProgress?: (s: string) => void): Promise<AppView> => {
    const sleep = (ms: number) => new Promise(r => setTimeout(r, ms));
    const since = new Date().toISOString();
    // stopped: a stages request may have been in flight at the moment of completion — otherwise a late onProgress marks the
    // card busy again
    let stopped = false;
    const timer = setInterval(async () => { if (stopped) return; const st = await api.stages(name, since); if (!stopped && st.length) onProgress?.(st[st.length - 1]); }, 2500);
    try { return await api.installWaitInner(name, s => { if (!stopped) onProgress?.(s); }); } finally { stopped = true; clearInterval(timer); }
  },
  installWaitInner: async (name: string, onProgress?: (s: string) => void): Promise<AppView> => {
    const sleep = (ms: number) => new Promise(r => setTimeout(r, ms));
    for (let attempt = 0; attempt < 2; attempt++) {
      try { return await call<AppView>('POST', `/apps/${name}/install`); }
      catch (e) {
        if (!(e instanceof OfflineError)) throw e;
        onProgress?.(t('api.waitingCore')); await sleep(2500);
        const a = await call<AppView>('GET', `/apps/${name}`).catch(() => null);
        if (a?.installed) { attempt = 2; }
      }
    }
    // the request went out but the answer was lost: wait until
    // the stack comes up
    for (let i = 0; i < 100; i++) {
      await sleep(3000);
      const a = await call<AppView>('GET', `/apps/${name}`).catch(() => null);
      if (a?.installed && a.url && (a.state === 'running' || i > 20)) return a;
      onProgress?.(a?.installed ? t('api.startingState', { state: a.state ?? '…' }) : t('api.installing'));
    }
    throw new Error(t('api.installTimeout'));
  },
  remove: (name: string, purge = false) => call<void>('DELETE', `/apps/${name}${purge ? '?purge=true' : ''}`),
  /** Removal with the same resilience to a connection drop as installWait: retry the request and wait until the app disappears. */
  removeWait: async (name: string, purge = false, onProgress?: (s: string) => void): Promise<void> => {
    const sleep = (ms: number) => new Promise(r => setTimeout(r, ms));
    const since = new Date().toISOString();
    let stopped = false;
    const timer = setInterval(async () => { if (stopped) return; const st = await api.stages(name, since); if (!stopped && st.length) onProgress?.(st[st.length - 1]); }, 2500);
    try { await api.removeWaitInner(name, purge); } finally { stopped = true; clearInterval(timer); }
  },
  removeWaitInner: async (name: string, purge = false): Promise<void> => {
    const sleep = (ms: number) => new Promise(r => setTimeout(r, ms));
    for (let attempt = 0; attempt < 2; attempt++) {
      try { await call<void>('DELETE', `/apps/${name}${purge ? '?purge=true' : ''}`); return; }
      catch (e) {
        if (!(e instanceof OfflineError)) throw e;
        await sleep(2500);
        const a = await call<AppView>('GET', `/apps/${name}`).catch(() => null);
        if (a && !a.installed) return;
      }
    }
    for (let i = 0; i < 60; i++) {
      await sleep(3000);
      const a = await call<AppView>('GET', `/apps/${name}`).catch(() => null);
      if (a && !a.installed) return;
    }
    throw new Error(t('api.removeTimeout'));
  },
  logs: (name: string, tail = 100) => call<string>('GET', `/apps/${name}/logs?tail=${tail}`),
  settings: (name: string, values: Record<string, string>) => call<AppView>('PUT', `/apps/${name}/settings`, values),
  overrides: (name: string) => call<{ env: string; compose: string; effective_compose: string }>('GET', `/apps/${name}/overrides`),
  putOverrides: (name: string, o: { env: string; compose: string }) => call<AppView>('PUT', `/apps/${name}/overrides`, o),
  /** Host access: `accepted` replaces the owner's whole decision for the app; nothing is redeployed or stopped. */
  setHostAccess: (name: string, accepted: string[]) => call<AppView>('PUT', `/apps/${name}/host-access`, { accepted }),
  /** What an app that reads Docker may see; takes effect at once, without a redeploy. */
  setDockerAccess: (name: string, scope: DockerScope) => call<AppView>('PUT', `/apps/${name}/docker-access`, { scope }),
  /** What is open on the host; an older core answers 404. */
  exposure: () => call<Exposure>('GET', '/system/exposure', undefined, { timeoutMs: 15000, retries: 1 }),
  fileRoots: () => call<{ id: string; title: string; kind: string }[]>('GET', '/files/roots'),
  fileList: (root: string, path: string) => call<{ root: string; path: string; entries: { name: string; dir: boolean; size: number; modified?: string | null; text: boolean }[] }>('GET', `/files/${root}/list?path=${encodeURIComponent(path)}`),
  fileReadUrl: (root: string, path: string) => guardUrl(`/api/files/${encodeURIComponent(root)}/read?path=${encodeURIComponent(path)}`),
  fileRead: async (root: string, path: string) => { const r = await fetch(api.fileReadUrl(root, path)); if (!r.ok) await loginGate(r); if (!r.ok) throw new Error(await r.text()); return r.text(); },
  fileWrite: (root: string, path: string, content: string) => call<void>('PUT', `/files/${root}/write?path=${encodeURIComponent(path)}`, { content }),
  fileUpload: async (root: string, path: string, file: File) => { const r = await fetch(guardUrl(`/api/files/${root}/upload?path=${encodeURIComponent(path)}`), { method: 'POST', body: file }); if (!r.ok) await loginGate(r); if (!r.ok) throw new Error(await r.text()); },
  fileMkdir: (root: string, path: string) => call<void>('POST', `/files/${root}/mkdir?path=${encodeURIComponent(path)}`),
  fileRename: (root: string, path: string, to: string) => call<void>('POST', `/files/${root}/rename?path=${encodeURIComponent(path)}`, { to }),
  fileDelete: (root: string, path: string) => call<void>('DELETE', `/files/${root}/delete?path=${encodeURIComponent(path)}`),
  setOpen: (name: string, open: 'iframe' | 'newtab') => call<AppView>('PUT', `/apps/${name}/open`, { open }),
  link: (name: string, provider: string) => call<AppView>('POST', `/apps/${name}/links`, { provider }),
  unlink: (name: string, provider: string) => call<AppView>('DELETE', `/apps/${name}/links/${provider}`),
  setShared: (name: string, shared: boolean) => call<AppView>('PUT', `/apps/${name}/shared`, { shared }),
  rotate: (name: string, key: string) => call<AppView>('POST', `/apps/${name}/settings/${key}/rotate`),
  note: (name: string) => call<{ text: string }>('GET', `/apps/${name}/note`),
  setNote: (name: string, text: string) => call<void>('PUT', `/apps/${name}/note`, { text }),
  reveal: (name: string, key: string) => call<{ key: string; value: string }>('GET', `/apps/${name}/settings/${key}/reveal`),
  readme: async (name: string) => { const r = await fetch(guardUrl(`/api/apps/${name}/readme`)); if (!r.ok) await loginGate(r); return r.ok ? r.text() : ''; },
  desktopSettings: () => call<any>('GET', '/settings/desktop'),
  putDesktopSettings: (v: unknown) => call<any>('PUT', '/settings/desktop', v),
};

export interface BackupConfig { enabled: boolean; hourly: number; daily: number; weekly: number; restic: boolean; restic_keep_daily: number; restic_keep_weekly: number; restic_keep_monthly: number; remote: string }
export interface DatasetInfo { name: string; mountpoint: string; used: number; snapshots: number; snapshots_used: number; last: number | null }
export interface BackupStatus { config: BackupConfig; datasets: DatasetInfo[]; restic_installed: boolean; restic_repo: string; restic_snapshots: number; restic_size: number; last: Record<string, any>; running: boolean }
export interface RestorePoint { snapshot: string; kind: string; created: number; path: string }
