// API client for the "Agents" app: a copy of the Desktop client, but all core calls go through the cloudos-agents
// service proxy (CORE = /agents/api/core → cloudd /api), and the service's own views — through OWN = /agents/api
// (agents.*). The types mirror the cloudd utoipa schemas (/api/openapi.json).
import { lang, t } from './i18n';
import { LANG_HEADER } from './lang.svelte';
import type { AskEntry } from './botItems';
import { forgetOwnerData } from './ownerData';
import { deviceId, named } from './device';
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
/** A provider the proxy can sign in (cloudd gateauth.rs `builtin_providers`, already filtered by the proxy's version):
 *  `min_version` — the first proxy version that has it, `v8` — started through the proxy's v8 API (Copilot). */
export interface GateProvider { id: string; title: string; flow: 'device' | 'callback' | 'code'; callback?: string | null; models?: string; since?: string; core?: boolean; min_version?: string; v8?: boolean }
/** Quotas of a proxy sign-in: `source: "quota"` — read from the proxy's quota provider, `"signals"` — observed in the
 *  provider's last answers through it (`observed_at` — when). */
export interface GateLimits { plan?: string | null; windows: LimitWindow[]; source?: 'quota' | 'signals'; observed_at?: string | null }
/** `quota_supported` — the proxy has a quota provider for this sign-in. */
export interface GateLogin { name: string; provider: string; label?: string | null; email?: string | null; status?: string | null; status_message?: string | null; disabled: boolean; unavailable: boolean; plan?: string | null; auth_index?: string | null; quota_supported?: boolean; limits?: GateLimits | null }
/** `providers` — every provider the plugin signs in (`provider` — the first of them). */
export interface GatePlugin { id: string; name?: string | null; version?: string | null; enabled: boolean; oauth: boolean; provider?: string | null; providers?: string[] }
/** `auth_required` / `auth_configured` — the download needs registry credentials, and whether the proxy has them. */
export interface GateStoreItem { id: string; name?: string | null; description?: string | null; version?: string | null; installed: boolean; auth_required?: boolean; auth_configured?: boolean }
/** `version` — the proxy's own (`X-CPA-VERSION`, null while unknown); `key_refused` — the management key was refused and
 *  the core does not send it for a while (`error` says why); `plugins_enabled` — the proxy's global switch of plugins
 *  (null — the proxy does not say). */
export interface GateTarget { app: string; title: string; kind: 'local' | 'external'; managed: boolean; reachable: boolean; error?: string | null; logins: GateLogin[]; plugins: GatePlugin[]; store: GateStoreItem[]; providers: GateProvider[]; version?: string | null; key_refused?: boolean; plugins_enabled?: boolean | null }
export interface GateAuth { targets: GateTarget[] }
export interface GateStart { app: string; provider: string; url: string; state: string; flow: 'device' | 'callback' | 'code'; user_code?: string | null; expires_in?: number; callback?: string | null; title?: string; core?: boolean }
/** Gate model: `id` — the real one (the proxy masks non-Claude models in the Anthropic list, `listed` — as it returned it), `provider` — the
 *  account channel of the proxy. */
export type ModelKind = 'chat' | 'image' | 'video' | 'tts' | 'audio' | 'embedding' | 'special';
export interface GateModel { id: string; listed?: string; owned_by?: string | null; type?: string | null; name?: string | null; context?: number | null; max_output?: number | null; provider?: string; provider_title?: string; kind?: ModelKind; family?: string }
/** Account as the core lists it. `has_identity` — the core knows who signed in (the identity itself never reaches the
 *  browser); `duplicate_of` — an older account with the same identity; `needs_login` — the sign-in is dead and the core no
 *  longer refreshes it; `login_unknown` — since when it is unknown whether the sign-in still works; `renewed` — only in the
 *  answer to a sign-in: it renewed this account instead of adding one. */
export interface Account { id: string; provider: string; kind: string; label: string; created_at: string; env_keys: string[]; files: string[]; imported_from?: string | null; pool?: boolean; stamp?: number; models?: string[]; has_identity?: boolean; duplicate_of?: string | null; needs_login?: NeedsLogin | null; login_unknown?: string | null; renewed?: boolean }
/** Why a sign-in needs a new one (cloudd accounts.rs `NeedsLogin`): `expired` — the refresh token's time ran out, `revoked` —
 *  revoked or used elsewhere; `message` — the core's text. */
export interface NeedsLogin { reason: 'expired' | 'revoked' | string; at: string; message: string }
/** A terminal sign-in that failed (cloudd accounts.rs `LoginFailure`, the `login` of the 422 answer of `/accounts/import`):
 *  the exit code, the sign-in file that is not there, the last lines of the terminal (masked by the core — foreign text,
 *  shown as text only), the CLI's version. */
export interface LoginFailure { provider: string; exit_code: number | null; missing: string | null; tail: string[]; version: string | null; message: string }
/** Subscription limit window: the provider id (five_hour, seven_day, primary…), share in %, reset (RFC 3339), window length in minutes; `label` —
 *  the name of a window that is not one of the account's own (a Codex model's own allowance, code review), shown ahead of the name made from the
 *  length. */
export interface LimitWindow { id: string; used_pct: number; resets_at?: string | null; window_mins?: number | null; label?: string | null }
export interface AccountLimits { account: string; provider: string; plan?: string | null; windows: LimitWindow[]; credits?: Record<string, unknown> | null; fetched_at: string; error?: string | null; /** the error in English, when it was said in another language: what it is known by */ en?: string | null; refreshed_token: boolean }
export interface SessionUsage { input: number; output: number; cache_read: number; cache_create: number; cost_usd: number; turns: number;
  /** a bot's conversation (agentd session.rs `Usage::cost_est_usd`): what its turns on an engine that names no price
   *  (Codex, pi, Oh My Pi, Antigravity) cost by the bot's table of prices — an estimate, never a part of `cost_usd`; its
   *  price is the two together (state.svelte.ts `costOf`). Absent — none */
  cost_est_usd?: number | null }
export interface SessionInfo { id: string; agent: string; cwd: string; title: string; label?: string | null; import_v?: number | null; journal_rev?: number | null; created_at: number; provider_session_id?: string | null; model?: string | null; permission_mode?: string | null; account?: string | null; status: 'starting' | 'idle' | 'working' | 'waiting' | 'exited' | 'error'; alive: boolean; last_seq: number; pending: number; usage: SessionUsage; last_text?: string | null; updated_at?: number; imported?: boolean; effort?: string | null; max_thinking_tokens?: number | null; service_tier?: string | null; cache_ttl?: string | null; tui?: string | null; background?: number; tasks?: TaskInfo[]; queued?: QueuedItem[]; bot?: BotTag | null;
  /** the owner stopped a turn while messages waited — the queue hands nothing over until "Continue", a new message of the owner's,
   *  or "Clear" (never set in a bot's conversation: those have their own pause) */
  queue_paused?: boolean;
  /** a chat that is no bot's whose turn the usage limit cut — until when (ms) the messages of its queue wait: they go by themselves then, at once by
   *  "Continue", on another account when the chat is taken there. Absent while nothing waits there. Read through botPause.ts `queueUntil` */
  queue_until?: number | null;
  /** its last turn was cut by a restart of the adapter (`restart`) and gets no answer; while the chat is at rest and nothing has been said in it since.
   *  Absent otherwise. Read through canvasBoards.ts `cutOff` */
  cut_by?: string | null;
  /** a conversation of a bot whose queued messages wait for more than its own turn: `slot` — as many of the bot's
   *  conversations are in a turn as it may have at once (its `max_threads`), and this one goes when one of them ends its
   *  turn; `budget` — what the conversation spent without the owner's word has reached the bot's budget of a
   *  conversation, and the bot's events in its queue wait for the owner's message (which goes as always and starts the
   *  count anew); absent otherwise. `queued_total` — the list form only, when the queue is longer than its summaries */
  waits_for?: string | null; queued_total?: number;
  /** how many turns ended not quietly since agentd started (an adapter that knows the quiet end of a turn says it always), and
   *  `quiet: true` while the last turn ended quietly, until the next one begins */
  loud_ends?: number | null; quiet?: boolean | null;
  /** how many answers the chat has had in its life — turns that ended with words for the owner or with an error —, the line the last of them ended on, and when (ms). An adapter of before says none */
  answers?: { n: number; seq: number; at: number } | null;
  /** a conversation of a bot with a wait: when it wakes it (ms — the wait's time, or the midnight of one the day budget
   *  holds); absent — no wait, or its wake waits in the queue already (the queue shows it) */
  wait_until?: number | null;
  /** with `waits_for: "budget"`: what the conversation spent without the owner's word, its limit, its turns without a price
   *  — at the moment the budget stopped the bot's events; the hub checks the numbers. Absent — an agent from before */
  budget?: { spent_usd?: unknown; budget_usd?: unknown; unpriced_turns?: unknown } | null;
  /** a conversation of a bot: its turns left without a price when they ended — in neither `usage.cost_usd` nor
   *  `cost_est_usd`; absent — none */
  unpriced_turns?: number | null;
  /** the subscription limit the conversation hit (agentd session.rs `set_limit_hit`): when (`at`, Unix seconds), the
   *  provider's window and when it resets (RFC 3339, or a number), where it was read; cleared by a turn that went and by a
   *  move to another account. The workspace's word: read through botWorkers.ts `limitOf` */
  limit_hit?: { at?: unknown; window?: unknown; resets_at?: unknown; source?: unknown } | null;
  /** a conversation by voice goes on with this chat — on which device, since when (ms; null — it is being set up) */
  voice_call?: { device: string; since?: number | null } | null;
  /** the chat is a step's of a run of a workflow — the mark the service puts on it, never the workspace (flowsLite.ts `stepOfChat`) */
  flow?: unknown;
  /** the chat is a bot's place in a room of the bots — the room's id, by the service (`"gone"` — the room was deleted); `origin: "room"` is the workspace's word of
   *  the same (roomsLite.ts `roomOfChat`) */
  room?: unknown; origin?: unknown;
  /** a living conversation of a bot whose process the adapter stopped at rest: `status: exited`, no process; the owner's
   *  next message starts it by itself (`POST …/prompt` answers `{queued}`), the first `DELETE` only takes the mark off
   *  (202). Absent — the ordinary state (state.svelte.ts `asleep`) */
  asleep?: boolean;
  /** a bot's conversation or worker that the usage limit of its account holds: when it goes on by itself (ms) — with any word
   *  of `waits_for`: while it is there the owner's message waits for that reset too. Absent with `waits_for: "limit"` — the
   *  chain of continuations ended: it waits for the owner's word or another sign-in. The workspace's word: read through
   *  botPause.ts `limitUntil` */
  limit_until?: number | null;
  /** a bot's conversation or worker whose new sign-in waits: `{account, at, why}` — the account its record takes (null — the project's gate),
   *  when it was ordered, and when it moves: `turn` — after its turn, `terminal` — after the owner's terminal, `exit` — when its process
   *  ends. The workspace's word (the hub lets only this shape through): read through botLimits.ts `accountNextOf` */
  account_next?: unknown;
  /** the owner's choice of another engine that waits for the chat's next message — `{agent, model, effort, tier, account, mode: {from, to}, back, at, waits,
   *  tasks}` —, and the engine the chat has just left while a return to it costs no retelling — `{agent, model, account}`. The workspace's word (the hub
   *  lets only these shapes through): read through engineNext.ts */
  engine_left?: unknown;
  engine_next?: unknown;
  /** a bot's worker whose going on by itself is called off (the bot's `stop_worker`, "Stop everything", the owner's stop or narrowing):
   *  `false` — it does not go on by itself, at `limit_until` either, until a message comes into its queue; never said of one at work. Absent
   *  — anything else, and an adapter from before. The hub lets only `false` through: read through botPause.ts `offOf` */
  continues?: boolean | null }
/** Whose conversation a session is (workspace bots): a conversation of the bot itself — its common chat, a conversation
 *  opened next to it, a former chat or a closed conversation: which of them, the bot's record says (`chat_session`,
 *  `threads`) —, or a worker the bot started: `by` is the conversation that started it, `task` the short title the bot
 *  gave. */
export interface BotTag { id: string; kind: 'chat' | 'worker'; by?: string | null; task?: string | null;
  /** a worker's way in: `chat` — the one of the bot's conversation, on its engine; `workspace` — the workspace's own (the
   *  project's gate); `account` — another account (the core moved it to one of the pool, or the owner gave it one). Absent
   *  — a worker from before; a word the hub does not know it takes out */
  entry?: string | null }
/** A queued message. The answers for one conversation carry it whole, with what it is besides the owner's words: an
 *  event of a bot (`bot_event`: a worker's, the one before a compaction), a bot's message (`from_bot`); a list carries a
 *  summary — the text cut (`cut`), no `bot_event`. */
export interface QueuedItem { id: string; content: any; ts: number; bot_event?: { type: string; worker?: string; title?: string; pct?: number; wait?: number; reason?: string; item?: number;
  /** `worker_limit`: the window of the limit, when it resets (RFC 3339), whether the core keeps a pool of accounts for the
   *  worker's engine */
  window?: unknown; resets_at?: unknown; pool?: unknown;
  /** `worker_limit` — when the worker goes on by itself (ms; null — it does not), whether it stood after its continuations,
   *  whether the day budget puts it off; `limit_over` — the system's word to go on after the limit, its number in the chain
   *  (`n`); `wait_over` — the wait it is the wake of (`wait`: the owner ends it by "×") */
  continues_at?: unknown; stood?: unknown; day_budget?: unknown; n?: unknown } | null; from_bot?: { id: string; name?: string } | null; cut?: boolean;
  /** the permanent id it goes under: `retry:<seq>` — the request the usage limit cut, once more; `limit:<seq>`
   *  — the system's word to go on; `in:<n>` — an entry of the host's inbox */
  qid?: string | null;
  /** an entry of the host's inbox: the list's summary says `"scheduled"` of a message the owner scheduled — while the bot is
   *  paused it waits; the whole record carries `{home, kind, at?}` */
  inbox?: unknown;
  /** the owner's answer to a question of a bot on its item: the content is the text for the bot; what to show of it the
   *  mark says, and a list's summary of the queue keeps the mark too */
  item_answer?: { n: number; ask: number; option?: number; label?: string; words?: string; title?: string; question?: string } | null }
export interface Scheduled { id: string; project: string; session: string; content: string; at: number; status: string; created_at: number; sent_at?: number | null; note?: string | null; error?: string | null;
  /** a message to a bot's conversation that went to the host's inbox when it was due: the number of its record — what became of it
   *  is that record's (botInbox.ts) */
  inbox?: number | null }
/** Claude Code background task after a turn (background Bash, Agent, Workflow…): from `task_started`, lives until
 *  `task_notification`. */
/** A background task of Claude Code as the adapter keeps it while it runs. From an adapter with `task_meta` only the top-level work
 *  left in the background is listed — not a subagent's own commands (`owned_by_subagent`), not a foreground command —, with what the
 *  engine said of it at the start and says as it goes (`now` — what it is at, `usage`). */
export interface TaskInfo { task_id: string; tool_use_id?: string | null; task_type?: string | null; description?: string | null; workflow_name?: string | null; started_at?: number; status?: string;
  is_backgrounded?: boolean; owned_by_subagent?: boolean; parent_task_id?: string | null; subagent_type?: string | null; now?: string | null; last_tool_name?: string | null; usage?: { total_tokens?: number; tool_uses?: number; duration_ms?: number } | null }
/** The owner's choice of another engine for a chat (cloudd enginemove.rs `EngineBody`), with what it runs on there — a field left out is the engine's own, or, on
 *  the way back to the engine just left, what the chat had there. `account` — an account's id, '' — the project's gate; left out — found by the core. `wait_tasks:
 *  false` beside the engine that waits already — only "don’t wait" its background work. `scope: 'chat'` — a bot's chat next to its main one, alone */
export interface EngineChoice { agent: string; model?: string | null; context_window?: number | null; effort?: string | null; account?: string; wait_tasks?: false; scope?: 'chat' }
export type SessionEvent = { seq: number; ts: number; kind: string } & Record<string, any>;
/** Session capabilities for the chat adapters (agentd `caps`): models and slash commands of the installed CLI, efforts, modes, Codex
 *  context. */
export interface Caps { provider: string;
  /** what the adapter takes for this conversation: the end of a file (`…/fs/file?tail=`), a queued message handed into the running
   *  turn (Claude Code, not a bot's conversation), a queue that waits after the owner's stop */
  fs_tail?: boolean; steer?: boolean; queue_pause?: boolean;
  /** this chat can go on on another engine — yes, or a level (absent — an adapter from before) */
  engine_switch?: boolean | number;
  /** a conversation by voice with this chat — `yes`, or the code of why not (agentd voicecall.rs `may`): `route` — not by a
   *  subscription, `off` — the owner has not allowed them, `engine`, `bot`, `server`; absent — an adapter from before */
  voice_call?: string;
  mcp?: number; models: { value?: string; label?: string; description?: string; resolved?: string; efforts?: string[]; effort_hints?: Record<string, string>; default_effort?: string | null; tiers?: { id: string; name: string; description?: string }[]; default?: boolean; hidden?: boolean; fast?: boolean }[]; effort_hints?: Record<string, string>; default_effort?: string | null; tiers?: { id: string; name: string; description?: string }[]; commands: { name: string; description?: string; argumentHint?: string }[]; efforts: string[]; effort?: string | null; max_thinking_tokens?: number | null; service_tier?: string | null; modes: string[]; token_usage?: any; context_window?: number | null; bypass_allowed?: boolean; account?: any; output_style?: string | null; fast_mode?: string | null; protocol?: 'acp' | string; mode_options?: { id: string; name: string; description?: string }[]; current_mode?: string | null; acp_usage?: { used?: number; size?: number; cost?: any } | null; auth_methods?: any[]; config_options?: any; features: { commands: boolean; files: boolean; effort: boolean; fast: boolean; fast_reason?: string | null; thinking?: boolean; compact: boolean;
    /** false — the engine said a message to it carries no picture (an ACP agent's `promptCapabilities.image`; DeepSeek Harness until
     *  it says yes): no clip, no camera, no paste. Absent — pictures are taken, as with every engine that does not name it. */
    images?: boolean } }
/** Workspace engine (agentd engines.rs): what is installed, how to install. */
export interface Engine { id: string; title: string; protocol: 'claude' | 'codex' | 'acp' | 'agy'; icon: string; bin: string; npm: string[]; installed: boolean; path?: string | null; version?: string | null; missing: string[]; login_hint: string; model_flag?: string | null;
  /** has the engine a terminal interface of its own (agentd engines.rs); false — DeepSeek Harness: no "TUI" item, no CLI tab.
   *  Absent — an adapter from before: every engine it lists has one */
  tui?: boolean;
  /** what a bot can be on this engine (agentd bots.rs `engine_bot`); null — not an engine a bot runs on; absent —
   *  an older adapter (a bot runs on Claude Code only) */
  bot?: EngineBot | null;
  /** what a bot's worker can be on this engine (agentd bots.rs `engine_worker`): for each of the owner's choices the
   *  permission mode it starts in, the checks between it and the workspace, whether only a full bot starts it; whether the
   *  core keeps a pool of accounts for the engine. Null — no worker runs here; absent — an adapter from before (its
   *  workers run on Claude Code only). The workspace's word: read through botWorkers.ts `engineWorker` */
  worker?: unknown }
/** How the bot's start text reaches an engine: an appended system prompt, the engine's own parameter for instructions, a
 *  rules file it reads from its directory, the first message of the conversation. */
export type BotDelivery = 'system_prompt' | 'instructions' | 'rules_file' | 'preamble';
/** What a bot does not have on an engine: the dispatcher; the event before a compaction (it reads Claude Code's own count);
 *  its rules after a compaction (they came with the first message); a mode that acts without asking. */
export type BotLack = 'dispatcher' | 'context_near_full' | 'rules_after_compaction' | 'acting_without_asking';
/** `modes` — the bot's modes there; `delivery` / `delivery_in_home` — how its start text gets there (in its own home);
 *  `tools` — the bot's tools as an MCP server or as the command `cloudos-agentd bot`; `permission_mode` — the mode a full bot
 *  runs in (null — its record's own); `note` — why only with hands, in the owner's words (null where both modes are). */
export interface EngineBot { modes: ('dispatcher' | 'full')[]; delivery: BotDelivery; delivery_in_home: BotDelivery; tools: 'mcp' | 'command'; permission_mode: string | null; lacks: BotLack[]; note: string | null }
export interface PtyInfo { id: string; title: string; cwd: string; cmd: string[]; cols: number; rows: number; pid?: number | null; alive: boolean; exit_code?: number | null; created_at: number; clients: number; session?: string | null; tui?: boolean }
export interface FsEntry { name: string; kind: 'dir' | 'file'; link: boolean; size: number; mtime: number; mode: number }
export interface FsList { path: string; home: string; entries: FsEntry[] }
export interface GitEntry { path: string; x: string; y: string; staged: boolean; unstaged: boolean; kind: 'changed' | 'renamed' | 'unmerged' | 'untracked' | 'ignored' }
export interface GitBranch { name: string; upstream?: string | null; current: boolean; short: string; ts: number; subject: string }
export interface GitWorktree { path: string; name: string; head?: string | null; branch?: string | null; bare: boolean; detached: boolean; locked: boolean; main: boolean; current: boolean; changes: number }
export interface GitStatus { repo: boolean; cwd: string; reason?: string; head?: string; upstream?: string | null; ahead?: number; behind?: number; entries?: GitEntry[] }
export interface GitCommit { hash: string; short: string; author: string; ts: number; subject: string }
export interface ComponentHealth { name: string; status: string; detail?: string | null }
export interface WorkspaceApp { slug: string; display_name: string; url: string; health: string }
export interface WorkspaceView { id: string; name: string; status: string; agent_status?: string | null; instance?: string | null; ip?: string | null; apps: WorkspaceApp[]; url: string }
export interface ProjectView { name: string; spec: ProjectSpec; network: string; subnet: string; gate: ComponentHealth; workspace?: WorkspaceView | null; grants: Grant[]; missing_capabilities: string[]; grant_env: Record<string, string[]>; available_capabilities: string[]; providers?: Record<string, string[]>; agents?: AgentsSummary | null }
export interface RouteSpec { mode: 'path' | 'port' | 'host'; prefix?: string | null; port?: number | null; open: 'iframe' | 'newtab' }
/** Manifest/recommendation text translations by UI language (store-utils: descOf, reasonOf). */
export interface I18nText { description?: string | null; reason?: string | null }
export interface AppManifest { name: string; title?: string | null; description?: string | null; i18n?: Record<string, I18nText>; icon?: string | null; type: 'app' | 'system' | 'external'; external?: { url_env: string; key_env?: string | null; check_path?: string | null } | null; provides: string[]; requires: string[]; route: RouteSpec; endpoint: { service: string; port: number }; origin: string; upstream?: { source?: string; author?: string; version?: string; categories?: string[]; tags?: string[]; website?: string; release_notes?: string; template?: string } | null; settings: AppSetting[]; env: Record<string, string | { generate: string }>; login: LoginSpec; recommended?: { rank: number; reason: string; i18n?: Record<string, I18nText> } | null; host_docker_socket: boolean; notes: string[]; gallery: string[]; readme?: string | null; website?: string | null; tags: string[] }
export interface LoginSpec { mode: 'generated' | 'default' | 'app' | 'none' | 'external'; user?: string | null; password?: string | null; path?: string | null; note?: string | null }
export interface AppSetting { env: string; type: string; label?: string | null; hint?: string | null; required?: boolean; options?: { label: string; value: string }[] | null }
export interface AppView { name: string; manifest: AppManifest; installed: boolean; port?: number | null; url?: string | null; state?: string | null; granted_to: string[]; settings_values: Record<string, string>; links_to: string[]; links_from: string[]; shared_net: boolean; internal_url?: string | null; link_env: Record<string, string>; has_note: boolean }
export interface SystemStatus { edge_host: string; edge_alt_hosts?: string[]; coder_url: string; agents_url?: string; coder_user?: string; coder_password_set?: boolean; components: ComponentHealth[]; version: string; build?: string; setup_done?: boolean; update_available?: boolean; app_updates?: number }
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

export const CORE = '/agents/api/core';
export const OWN = '/agents/api';
/** No answer from the service — or the service could not ask the core whether this browser may in (503
 *  `login_unknown` / `login_unchecked`): then `message` is the service's own words. */
export class OfflineError extends Error { constructor(message?: string) { super(message || t('api.offline')); } }

// ---- the panel login: a refusal for want of a session sends the app to the login page, once ----
/** The key this app, the Desktop and the login page share (cloudd/login/app.js `arrived` clears it): when an app last sent
 *  this tab to the login page. */
const LOGIN_SENT_KEY = 'cloudos.login.sent';
/** An app the login page sent back at once (it saw a session) and that is refused again within this time does not go there
 *  again: the bounce is not run for ever — the refusal is shown as an error instead. */
const LOGIN_LOOP_MS = 15_000;
let loginSent = false;
/** The gate's refusal for want of a session: 401 with `error: "login_required"` (the core's and this service's alike). */
export function isLoginRequired(status: number, body: unknown): boolean {
  return status === 401 && !!body && typeof body === 'object' && (body as { error?: unknown }).error === 'login_required';
}
/** The service could not ask the core (panelgate.rs `unavailable`): 503 with `code` (or `error`) `login_unknown` /
 *  `login_unchecked` — no connection to the core, not a missing session. */
function isLoginUnknown(status: number, body: unknown): boolean {
  if (status !== 503 || !body || typeof body !== 'object') return false;
  const b = body as { code?: unknown; error?: unknown };
  return [b.code, b.error].some((v) => v === 'login_unknown' || v === 'login_unchecked');
}
const errorOf = (body: unknown) => (body && typeof body === 'object' && typeof (body as { error?: unknown }).error === 'string' ? (body as { error: string }).error : '');
/** Sends this tab to the login page, which brings it back here (`next`): once, however many requests were refused together.
 *  What the app keeps of the owner's data on the device goes first (ownerData.ts: the session ended or the device was
 *  disabled). False — it does not go (a bounce is suspected, `LOGIN_LOOP_MS`): the caller shows the refusal as it would any
 *  other. */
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
 *  settles; the service unable to ask the core is "no connection" (`OfflineError`). Anything else — back to the caller. */
async function loginGate(r: Response): Promise<void> {
  if (r.status !== 401 && r.status !== 503) return;
  let body: unknown = null;
  try { body = await r.clone().json(); } catch { return; }
  if (isLoginRequired(r.status, body) && toLoginPage()) return away<void>();
  if (isLoginUnknown(r.status, body)) throw new OfflineError(errorOf(body));
}
let socketProbeAt = 0;
/** A socket that had been open closed, and a reconnect failed before it opened: a browser does not tell why a handshake was
 *  refused, so the app asks once over HTTP — a refusal for want of a session (401) sends the tab to the login page like any
 *  other; anything else changes nothing. At most once in ten seconds; nothing is asked while the sockets come back. */
export function socketRefused(): void {
  const now = Date.now();
  if (loginSent || now - socketProbeAt < 10_000) return;
  socketProbeAt = now;
  void call<unknown>('GET', '/auth/state', undefined, { retries: 0, timeoutMs: 8000 }).catch(() => {});
}
/** The app refused to send a request whose path a workspace could have bent (guardUrl) */
export class BadPathError extends Error { constructor() { super(t('api.badPath')); } }
/** The second line against a workspace's ids in request paths (path 3): the browser folds `.` and `..` segments, so a
 *  conversation id `../../../projects/x?` from a snapshot turned "Stop" into `DELETE /projects/x`. The path before `?` is
 *  decoded once and refused when a segment is `.` or `..`, or when it holds a backslash, a control character, a `?` or `#` of
 *  its own, or an encoded slash or backslash (encoded twice too). Every URL the app builds from pieces for a request, a
 *  socket, a link or a picture passes here; the URL comes back unchanged. */
export function guardUrl(url: string): string {
  const raw = url.replace(/^[a-z][a-z\d+.-]*:\/\/[^/?#]*/i, '').split('?', 1)[0];
  let path: string;
  try { path = decodeURIComponent(raw); } catch { throw new BadPathError(); }
  if (raw.includes('#') || /%(2f|5c)/i.test(raw) || /[\\?#\u0000-\u001f\u007f]|%(2f|5c|2e)/i.test(path) || path.split('/').some(s => s === '.' || s === '..')) throw new BadPathError();
  return url;
}
/** An id a workspace reports (a conversation, a terminal, a queued message, a background task) is taken only when it is
 *  plain: 1–120 ASCII letters, digits and `-_.:`, not `.`, without `..` — the same rule as the service's `plain_id`
 *  (agents/src/ids.rs). */
export const plainId = (id: unknown): id is string => typeof id === 'string' && id.length > 0 && id.length <= 120 && id !== '.' && /^[A-Za-z0-9._:-]+$/.test(id) && !id.includes('..');
/** The request hung longer than the per-attempt limit: non-idempotent requests must not be retried — the server may
 *  have accepted it */
export class TimeoutError extends Error { constructor() { super(t('api.timeout')); } }
/** The core answered with an error status: the message is its `error`, `status` and `body` (the parsed JSON, or the raw
 *  text) stay for the callers that read more of it (the 422 of a failed terminal sign-in). */
export class HttpError extends Error { constructor(message: string, readonly status: number, readonly body: unknown) { super(message); } }
/** … of a request made by hand: with its body, where the English of its words is (`told`) */
async function refused(r: Response): Promise<HttpError> { const b = (await r.json().catch(() => null)) as { error?: string } | null; return new HttpError(b?.error ?? `HTTP ${r.status}`, r.status, b); }
/** The words an error is known by: the English a service gives beside the shown ones (`en` of its answer); of a service from before the languages — the words themselves */
export const told = (e: unknown): string => { const en = ((e as { body?: unknown } | null)?.body as { en?: unknown } | null | undefined)?.en; return typeof en === 'string' ? en : e instanceof Error ? e.message : String(e); };
/** Default per-attempt limit for GET: on a bad channel the spinner must not hang for minutes */
const GET_TIMEOUT = 20000;

/** timeoutMs — the per-attempt limit (a hung request counts as a network error), retries — how many times to retry a GET (3 by default). */
async function call<T>(method: string, path: string, body?: unknown, opts: { timeoutMs?: number; retries?: number; headers?: Record<string, string> } = {}): Promise<T> {
  let r: Response | undefined;
  const url = guardUrl(`${CORE}${path}`);
  const retries = method === 'GET' ? (opts.retries ?? 3) : 0;
  const timeoutMs = opts.timeoutMs ?? (method === 'GET' ? GET_TIMEOUT : undefined);
  // a GET is safe to retry: the browser on the same host drops requests when docker networks change (ERR_NETWORK_CHANGED), the mobile
  // network flickers
  for (let attempt = 0; ; attempt++) {
    const ctl = timeoutMs ? new AbortController() : undefined;
    const timer = ctl ? setTimeout(() => ctl.abort(), timeoutMs) : undefined;
    try {
      r = await fetch(url, { method, headers: { [LANG_HEADER]: lang.lang, ...(body ? { 'Content-Type': 'application/json' } : {}), ...(opts.headers ?? {}) }, body: body ? JSON.stringify(body) : undefined, cache: 'no-store', signal: ctl?.signal });
      break;
    } catch (e) {
      // a hung non-idempotent request is a separate error: it must not be retried, the server may have
      // accepted it
      if (method !== 'GET' && (e as { name?: string })?.name === 'AbortError') throw new TimeoutError();
      // the browser knows there is no network (the installed app offline) — do not wait for three retries, "no
      // connection" right away
      if (attempt >= retries || (typeof navigator !== 'undefined' && navigator.onLine === false)) throw new OfflineError();
      await new Promise(res => setTimeout(res, 1200 * (attempt + 1)));
    } finally { if (timer) clearTimeout(timer); }
  }
  if (!r) throw new OfflineError();
  if (r.status === 204) return undefined as T;
  const text = await r.text();
  if (!r.ok) {
    let msg = text; let parsed: unknown = text;
    try { parsed = JSON.parse(text); msg = (parsed as { error?: string } | null)?.error ?? text; } catch {}
    // the panel login: no session — to the login page; the service unable to ask the core — no connection
    if (isLoginRequired(r.status, parsed) && toLoginPage()) return away<T>();
    if (isLoginUnknown(r.status, parsed)) throw new OfflineError(errorOf(parsed));
    throw new HttpError(msg || `HTTP ${r.status}`, r.status, parsed);
  }
  try { return JSON.parse(text) as T; } catch { return text as T; }
}

const waitedHeader = (ms: number): Record<string, string> => (ms > 0 ? { 'X-Agents-Waited': String(Math.round(ms)) } : {});
export const api = {
  // presence header: the core pushes to the phone only if there was no visible Desktop tab for a minute and a
  // half
  status: () => call<SystemStatus>('GET', '/status', undefined, { timeoutMs: 6000, retries: 1, headers: { 'X-Desktop-Presence': typeof document !== 'undefined' && document.visibilityState === 'visible' ? 'visible' : 'hidden' } }),  // connectivity poll: short, so the next poll does not wait for a hung one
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
    const r = await fetch(`${CORE}/updates/upload?name=${encodeURIComponent(f.name)}`, { method: 'POST', body: f });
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
  projects: () => call<ProjectView[]>('GET', '/projects'),
  // Agent Runtime: workspace terminals via cloudos-agentd; the stream is the ptyWsUrl WebSocket
  agentd: (name: string) => call<AgentdHealth>('GET', `/projects/${name}/agentd`),
  ptys: (name: string) => call<PtyInfo[]>('GET', `/projects/${name}/ptys`),
  engines: (name: string, refresh = false) => call<{ engines: Engine[] }>('GET', `/projects/${name}/engines${refresh ? '?refresh=1' : ''}`),
  engineInstall: (name: string, id: string) => call<PtyInfo>('POST', `/projects/${name}/engines/${id}/install`, {}),
  ptyCreate: (name: string, body: { cmd?: string[]; cwd?: string; cols?: number; rows?: number; title?: string; session?: string; engine?: string }) => call<PtyInfo>('POST', `/projects/${name}/ptys`, body),
  // workspace files and git (the Files and Git renderings of the session card) —
  // via agentd
  fsList: (name: string, path: string, opts?: { timeoutMs?: number; retries?: number }) => call<FsList>('GET', `/projects/${name}/fs?path=${encodeURIComponent(path)}`, undefined, opts),
  fsFileUrl: (name: string, path: string, download = false) => guardUrl(`${CORE}/projects/${encodeURIComponent(name)}/fs/file?path=${encodeURIComponent(path)}${download ? '&download=1' : ''}`),
  /** the end of a file — the last `bytes` of it, from the start of a line (an adapter with `fs_tail`): the output of a command left in the background */
  fsTail: async (name: string, path: string, bytes: number) => { const r = await fetch(`${api.fsFileUrl(name, path)}&tail=${bytes}`); if (!r.ok) await loginGate(r); if (!r.ok) throw await refused(r); return r.text(); },
  fsReadText: async (name: string, path: string) => { const r = await fetch(api.fsFileUrl(name, path)); if (!r.ok) await loginGate(r); if (!r.ok) throw await refused(r); return r.text(); },
  fsWrite: async (name: string, path: string, body: Blob | string) => { const r = await fetch(guardUrl(`${CORE}/projects/${name}/fs/file?path=${encodeURIComponent(path)}`), { method: 'PUT', body }); if (!r.ok) await loginGate(r); if (!r.ok) throw await refused(r); return r.json() as Promise<{ path: string; size: number }>; },
  fsMkdir: (name: string, path: string) => call<{ path: string }>('POST', `/projects/${name}/fs/mkdir`, { path }),
  fsRename: (name: string, from: string, to: string) => call<{ path: string }>('POST', `/projects/${name}/fs/rename`, { from, to }),
  fsDelete: (name: string, path: string, recursive = false) => call<void>('DELETE', `/projects/${name}/fs?path=${encodeURIComponent(path)}&recursive=${recursive}`),
  gitStatus: (name: string, cwd: string) => call<GitStatus>('GET', `/projects/${name}/git/status?cwd=${encodeURIComponent(cwd)}`),
  gitDiff: (name: string, cwd: string, path?: string, staged = false, untracked = false) => call<{ diff: string; truncated: boolean }>('GET', `/projects/${name}/git/diff?cwd=${encodeURIComponent(cwd)}${path ? `&path=${encodeURIComponent(path)}` : ''}&staged=${staged}&untracked=${untracked}`),
  gitBranches: (name: string, cwd: string) => call<{ head: string; branches: GitBranch[]; remotes: string[] }>('GET', `/projects/${name}/git/branches?cwd=${encodeURIComponent(cwd)}`),
  gitWorktrees: (name: string, cwd: string) => call<{ cwd: string; worktrees: GitWorktree[] }>('GET', `/projects/${name}/git/worktrees?cwd=${encodeURIComponent(cwd)}`),
  /** Git panel actions: stage | unstage | discard | commit | checkout | fetch | pull | push | worktrees/add | worktrees/remove | worktrees/merge | suggest | init | remote */
  gitOp: (name: string, op: string, body: Record<string, unknown>) => call<any>('POST', `/projects/${name}/git/${op}`, body),
  gitLog: (name: string, cwd: string, n = 30) => call<{ entries: GitCommit[] }>('GET', `/projects/${name}/git/log?cwd=${encodeURIComponent(cwd)}&n=${n}`),
  ptyKill: (name: string, id: string) => call<void>('DELETE', `/projects/${name}/ptys/${encodeURIComponent(id)}`),
  ptyWsUrl: (name: string, id: string) => guardUrl(`${location.origin.replace(/^http/, 'ws')}${CORE}/projects/${encodeURIComponent(name)}/ptys/${encodeURIComponent(id)}/ws`),
  // agent sessions (Chat): the journal over the sessionWsUrl WebSocket, input and
  // answers — HTTP
  sessions: (name: string) => call<SessionInfo[]>('GET', `/projects/${name}/sessions`),
  /** Agent browser: headless Chromium in the workspace, shared by the agent (Playwright MCP) and the human (screencast) */
  browserStatus: (name: string) => call<BrowserStatus>('GET', `/projects/${name}/browser`),
  browserSet: (name: string, enabled: boolean) => call<BrowserStatus>('POST', `/projects/${name}/browser`, { enabled }, { timeoutMs: 70000 }),
  browserInstall: (name: string) => call<PtyInfo>('POST', `/projects/${name}/browser/install`, {}),
  browserWsUrl: (name: string, target = '') => guardUrl(`${location.origin.replace(/^http/, 'ws')}${CORE}/projects/${encodeURIComponent(name)}/browser/ws${target ? `?target=${encodeURIComponent(target)}` : ''}`),
  /** Workspace dev server preview: a port inside the workspace → an edge port route */
  previews: (name: string) => call<{ previews: PreviewRoute[] }>('GET', `/projects/${name}/previews`),
  previewAdd: (name: string, port: number) => call<PreviewRoute>('POST', `/projects/${name}/previews`, { port }),
  previewRemove: (name: string, port: number) => call<void>('DELETE', `/projects/${name}/previews/${port}`),
  /** `account`: an id — that account; '' — none, the gate of the project; absent — the core chooses (the project's default,
   *  the pool). */
  sessionCreate: (name: string, body: { agent?: string; cwd?: string; title?: string; resume?: string; model?: string; permission_mode?: string; cache_ttl?: string; account?: string }) => call<SessionInfo>('POST', `/projects/${name}/sessions`, body),
  sessionGet: (name: string, id: string) => call<{ info: SessionInfo; pending: unknown[]; caps?: Caps }>('GET', `/projects/${name}/sessions/${id}`),
  // composer: model effort, a provider request (context, file suggestions, usage) and the file search for
  // "@"
  sessionEffort: (name: string, id: string, effort: string | null, agent?: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/effort`, { effort, agent }),
  sessionThinking: (name: string, id: string, tokens: number | null, agent?: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/thinking`, { tokens, agent }),
  sessionTier: (name: string, id: string, tier: string | null, agent?: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/tier`, { tier, agent }),
  sessionCache: (name: string, id: string, ttl: string | null) => call<unknown>('POST', `/projects/${name}/sessions/${id}/cache`, { ttl }),
  ptyInput: (name: string, id: string, data: string) => call<void>('POST', `/projects/${name}/ptys/${encodeURIComponent(id)}/input`, { data }),
  // Claude sign-in by link and code (PKCE in the core): start → link, finish → the code from the
  // page → account
  oauthStart: (provider: 'claude' | 'codex' | 'claude-oauth' | 'codex-oauth' | 'antigravity', project?: string) => call<{ provider: string; state: string; url: string; hint: string; flow?: string; callback?: string; user_code?: string; interval?: number; expires_in?: number }>('POST', '/accounts/oauth/start', { provider, project }),
  oauthStatus: (state: string) => call<{ status: 'wait' | 'ok' | 'error'; error?: string | null; account?: Account; renewed?: boolean }>('GET', `/accounts/oauth/status?state=${encodeURIComponent(state)}`),
  // providers through the gate: OAuth sign-ins into the LLM proxy (Antigravity, Kimi, xAI, Codex, Claude, plugins) via the proxy's
  // Management API
  gateAuth: () => call<GateAuth>('GET', '/gate/auth'),
  gateAuthStart: (app: string, provider: string) => call<GateStart>('POST', '/gate/auth/start', { app, provider }),
  gateAuthStatus: (app: string, state: string) => call<{ status: 'wait' | 'ok' | 'error'; error?: string | null }>('GET', `/gate/auth/status?app=${encodeURIComponent(app)}&state=${encodeURIComponent(state)}`),
  /** `state` of the answer — the sign-in the pasted address really belongs to (an earlier link of the page included):
   *  its status is polled from then on */
  gateAuthCallback: (app: string, state: string, redirect_url: string) => call<{ status: string; done?: boolean; file?: string; state?: string | null }>('POST', '/gate/auth/callback', { app, state, redirect_url }),
  /** The owner left a sign-in through the proxy unfinished: the proxy drops it (a device code stops being polled). */
  gateAuthCancel: (app: string, state: string) => call<{ cancelled: boolean; core?: boolean }>('DELETE', `/gate/auth/session?app=${encodeURIComponent(app)}&state=${encodeURIComponent(state)}`),
  /** The proxy's global switch of plugins (off — no installed plugin loads). */
  gatePluginsGlobal: (app: string, enabled: boolean) => call<{ app: string; plugins_enabled: boolean }>('POST', '/gate/plugins/global', { app, enabled }),
  gateLoginDelete: (app: string, name: string) => call<void>('DELETE', `/gate/auth/login?app=${encodeURIComponent(app)}&name=${encodeURIComponent(name)}`),
  gateLoginDisabled: (app: string, name: string, disabled: boolean) => call<{ name: string; disabled: boolean }>('PATCH', '/gate/auth/login', { app, name, disabled }),
  gateModels: (project?: string) => call<{ targets: { app: string; title: string; models: GateModel[] }[] }>('GET', `/gate/models${project ? `?project=${encodeURIComponent(project)}` : ''}`),
  gatePluginInstall: (app: string, id: string) => call<any>('POST', '/gate/plugins/install', { app, id }),
  gatePluginEnabled: (app: string, id: string, enabled: boolean) => call<{ id: string; enabled: boolean }>('POST', '/gate/plugins/enabled', { app, id, enabled }),
  oauthFinish: (body: { state: string; code: string; label?: string }) => call<Account>('POST', '/accounts/oauth/finish', body),
  sessionControl: (name: string, id: string, req: Record<string, unknown>) => call<any>('POST', `/projects/${name}/sessions/${id}/control`, req),
  fsFind: (name: string, cwd: string, q: string, limit = 20) => call<{ suggestions: { path: string }[]; cwd: string }>('GET', `/projects/${name}/fs/find?cwd=${encodeURIComponent(cwd)}&q=${encodeURIComponent(q)}&limit=${limit}`),
  /** Events after `since` (up to `upto` if set); `lite` — lightweight tool results and inputs */
  /** the journals of the workspace searched by its adapter: which messages have the words (`hits[].seq`), chat by chat */
  sessionsSearch: (name: string, q: string, limit = 20) => call<{ sessions?: { session?: string; hits?: { seq?: number }[] }[] }>('GET', `/projects/${name}/search?q=${encodeURIComponent(q)}&limit=${limit}`),
  sessionEvents: (name: string, id: string, since = 0, upto?: number, lite = false) => call<SessionEvent[]>('GET', `/projects/${name}/sessions/${id}/events?since=${since}&limit=${upto != null ? Math.max(1, Math.min(5000, upto - since)) : 5000}${lite ? '&lite=1' : ''}`),
  /** One whole event by number ("show whole") */
  sessionEvent: (name: string, id: string, seq: number) => call<SessionEvent>('GET', `/projects/${name}/sessions/${id}/events/${encodeURIComponent(seq)}`),
  /** `waited` — how long it has waited on this device for the network or for its files (ms): what was said in the chat meanwhile the owner has not seen */
  sessionPrompt: (name: string, id: string, content: unknown, waited = 0) => call<SessionEvent>('POST', `/projects/${name}/sessions/${id}/prompt`, { content }, { timeoutMs: 30000, headers: waitedHeader(waited) }),
  /** (`by` — which of the owner's devices has answered) */
  sessionPermission: (name: string, id: string, body: { request_id: string; behavior: 'allow' | 'deny'; updated_input?: unknown; message?: string; answers?: unknown; remember?: boolean; scope?: 'session' | 'project' | 'user'; permissions?: unknown }) => call<SessionEvent>('POST', `/projects/${name}/sessions/${id}/permission`, { ...body, ...(named.on ? { by: deviceId() } : {}) }, { timeoutMs: 20000 }),
  sessionFork: (name: string, id: string, body: { at_seq?: number; title?: string } = {}) => call<SessionInfo>('POST', `/projects/${name}/sessions/${id}/fork`, body),
  sessionEdit: (name: string, id: string, body: { seq: number; content: unknown }, waited = 0) => call<SessionEvent>('POST', `/projects/${name}/sessions/${id}/edit`, body, { headers: waitedHeader(waited) }),
  sessionQueue: (name: string, id: string, content: unknown, waited = 0) => call<QueuedItem>('POST', `/projects/${name}/sessions/${id}/queue`, { content }, { timeoutMs: 30000, headers: waitedHeader(waited) }),
  // a queued message's and a background task's id come from the workspace (the session's own info, journal events, socket
  // messages): each goes into the path as one encoded segment, so a `?` or `/` in it cannot cut the path short — guardUrl
  // then refuses what decodes to a slash, `?` or `#`. The same for a journal event's number and a terminal's id.
  sessionUnqueue: (name: string, id: string, qid: string) => call<void>('DELETE', `/projects/${name}/sessions/${id}/queue/${encodeURIComponent(qid)}`),
  sessionTaskStop: (name: string, id: string, task: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/tasks/${encodeURIComponent(task)}/stop`, {}),
  // a queued message handed into the running turn; the queue after the owner's stop
  sessionQueueNow: (name: string, id: string, qid: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/queue/${encodeURIComponent(qid)}/now`, {}),
  sessionQueueResume: (name: string, id: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/queue/resume`, {}),
  sessionQueueClear: (name: string, id: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/queue/clear`, {}),
  permissionsGet: (name: string, scope: 'user' | 'project', cwd: string) => call<{ scope: string; path: string; exists: boolean; allow: string[]; deny: string[]; ask: string[]; default_mode?: string | null }>('GET', `/projects/${name}/permissions?scope=${scope}&cwd=${encodeURIComponent(cwd)}`),
  permissionsPut: (name: string, scope: 'user' | 'project', cwd: string, body: { allow: string[]; deny: string[]; ask: string[] }) => call<{ scope: string; path: string; allow: string[]; deny: string[]; ask: string[] }>('PUT', `/projects/${name}/permissions?scope=${scope}&cwd=${encodeURIComponent(cwd)}`, body),
  sessionInterrupt: (name: string, id: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/interrupt`, {}),
  /** The owner's "end the process" button of the memory card: the core ends the largest ordinary process of a workspace that is not calm */
  memoryKill: (name: string) => call<MemoryAction>('POST', `/projects/${name}/memory/kill`, {}),
  sessionMode: (name: string, id: string, mode: string, agent?: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/mode`, { mode, agent }),
  /** Own session name; an empty string brings back the auto-title */
  // owner's servers: the core keeps the records, the install script and the switch
  hosts: () => call<HostView[]>('GET', '/hosts'),
  hostAdd: (name: string, note = '') => call<HostView>('POST', '/hosts', { name, note }),
  hostEdit: (name: string, patch: { enabled?: boolean; note?: string; llm_url?: string }) => call<HostView>('PATCH', `/hosts/${encodeURIComponent(name)}`, patch),
  hostRemove: (name: string) => call<void>('DELETE', `/hosts/${encodeURIComponent(name)}`),
  hostCode: (name: string) => call<HostView>('POST', `/hosts/${encodeURIComponent(name)}/code`),
  hostProbe: (name: string) => call<HostView>('POST', `/hosts/${encodeURIComponent(name)}/probe`),
  hostUpdate: (name: string) => call<Record<string, unknown>>('POST', `/hosts/${encodeURIComponent(name)}/update`),
  sessionLabel: (name: string, id: string, label: string) => call<{ ok: boolean; label: string | null; title: string }>('POST', `/projects/${name}/sessions/${id}/label`, { label }),
  /** Antigravity: allow the declined tool call with a rule in the project scope, restart agy and ask it to continue. */
  sessionAllowRetry: (name: string, id: string, tool_use_id: string) => call<{ ok: boolean; rule: string; added: boolean; sent: boolean; queued: boolean }>('POST', `/projects/${name}/sessions/${id}/allow_retry`, { tool_use_id }),
  sessionModel: (name: string, id: string, model: string | null, context_window?: number | null, agent?: string) => call<unknown>('POST', `/projects/${name}/sessions/${id}/model`, { model, context_window: context_window ?? null, agent }),
  /** The first DELETE stops a chat, one that nothing runs of is removed with its journal; `stop` — only stopped, whatever has become of it by then: the owner
   *  pressed "Stop" on a record that may be a moment old */
  sessionDelete: (name: string, id: string, stop = false) => call<void>('DELETE', `/projects/${name}/sessions/${id}${stop ? '?stop=1' : ''}`),
  // terminal mode: the agent's native TUI on the same conversation in the session PTY; the stream —
  // ptyWsUrl
  sessionTui: (name: string, id: string, body: { bypass?: boolean; cols?: number; rows?: number }) => call<PtyInfo>('POST', `/projects/${name}/sessions/${id}/tui`, body),
  sessionTuiStop: (name: string, id: string) => call<void>('DELETE', `/projects/${name}/sessions/${id}/tui`),
  sessionWsUrl: (name: string, id: string, since = 0, lite = false) => guardUrl(`${location.origin.replace(/^http/, 'ws')}${CORE}/projects/${encodeURIComponent(name)}/sessions/${encodeURIComponent(id)}/ws?since=${since}${lite ? '&lite=1' : ''}`),
  usage: (name: string, since = 0) => call<Record<string, unknown>[]>('GET', `/projects/${name}/usage?since=${since}`),
  usageSummary: (days = 30) => call<UsageSummary>('GET', `/usage?days=${days}`),
  // agent accounts: registry, sign-in import from the workspace, the project default account, session
  // reassignment
  accounts: () => call<{ accounts: Account[]; defaults: Record<string, string>; blocked?: Record<string, string>; auto?: Record<string, Record<string, string>> }>('GET', '/accounts'),
  /** Account edit: name, the auto-switch pool flag */
  accountUpdate: (id: string, body: { label?: string; pool?: boolean }) => call<Account>('PATCH', `/accounts/${id}`, body),
  // subscription limits: all accounts in parallel (60 s cache in the core), refresh — anew
  accountLimits: (refresh = false) => call<{ limits: AccountLimits[] }>('GET', `/accounts/limits${refresh ? '?refresh=1' : ''}`, undefined, { timeoutMs: 45000, retries: 0 }),
  accountLimit: (id: string, refresh = false) => call<AccountLimits>('GET', `/accounts/${id}/limits${refresh ? '?refresh=1' : ''}`, undefined, { timeoutMs: 45000, retries: 0 }),
  accountCreate: (body: { provider: string; kind: string; label: string; env?: Record<string, string>; files?: Record<string, string> }) => call<Account>('POST', '/accounts', body),
  /** `pty` — the sign-in terminal the directory comes from: the core reads its exit code and last lines, and a failed sign-in is
   *  a 422 whose `login` is a `LoginFailure` (`HttpError.body`). */
  accountImport: (body: { provider: string; project: string; label?: string; dir?: string; pty?: string }) => call<Account>('POST', '/accounts/import', body),
  // subscription sign-in through a workspace terminal (claude auth login / codex login --device-auth); after exit — import from
  // the directory
  accountLogin: (body: { provider: 'claude' | 'codex' | 'antigravity'; project: string }) => call<{ pty: string; dir: string; project: string; provider: string }>('POST', '/accounts/login', body),
  /** Antigravity sign-in: the core watches the sign-in in the terminal itself — waiting | done (account) | error |
   *  cancelled | timeout */
  accountLoginStatus: (pty: string) => call<{ status: string; account?: string; label?: string; error?: string }>('GET', `/accounts/login/${pty}`),
  ptyText: (name: string, id: string) => call<{ id: string; alive: boolean; text: string }>('GET', `/projects/${name}/ptys/${encodeURIComponent(id)}/text`),
  accountDelete: (id: string) => call<void>('DELETE', `/accounts/${id}`),
  projectAccount: (name: string, account: string | null) => call<void>('PUT', `/projects/${name}/account`, { account }),
  /** another engine for the chat, from its next message on; `same` — it is on that engine, and what was asked with it was not set (no word at all — a core from
   *  before: its page). A refusal — 409, in the owner's words. And the choice taken back while it waits */
  sessionEngine: (name: string, id: string, next: EngineChoice) => call<{ switched?: 'same' | 'now' | 'message'; engine_next?: unknown; /** the core's word of a sign-in that stands in for another */ note?: unknown }>('POST', `/projects/${name}/sessions/${id}/engine`, next),
  sessionEngineBack: (name: string, id: string) => call<{ dropped: boolean }>('DELETE', `/projects/${name}/sessions/${id}/engine`),
  sessionAccount: (name: string, id: string, account: string | null) => call<SessionInfo>('POST', `/projects/${name}/sessions/${id}/account`, { account }),
  agentsAll: () => call<{ away: boolean; presence_seen_ms: number; projects: Record<string, AgentsSummary> }>('GET', '/agents'),
  // subscription to core notifications from the phone: ntfy server, topic, user and password (the secret — only on
  // request). The "Agents" canvas layout — in the core, shared across all of the owner's devices. Workspace
  // policy: whether the Claude Code permission bypass mode is allowed (managed-settings, the owner's decision)
  /** The managed Claude Code policy of every workspace: the bypass mode, and MCP rules no profile may pass (a claude.ai
   *  connector competing with a server connected as the installation) */
  agentsPolicyGet: () => call<{ bypass: boolean; deny?: string[] }>('GET', '/agents/policy'),
  agentsPolicyPut: (body: { bypass?: boolean; deny?: string[]; deny_add?: string[]; deny_remove?: string[] }) => call<{ bypass: boolean; deny?: string[]; applied: string[] }>('PUT', '/agents/policy', body),
  agentsLayoutGet: () => call<{ cards?: { project: string; kind: 'pty' | 'session'; id: string; w: number; h: number }[]; cols?: 0 | 1 | 2 | 3 } | null>('GET', '/agents/layout'),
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
  mcp: (name: string) => call<McpList>('GET', `/projects/${name}/mcp`),
  /** MCP server health via `claude mcp list`: ok | auth | fail | unknown with the CLI text */
  mcpHealth: (name: string, refresh = false) => call<{ servers: McpHealthRow[] }>('GET', `/projects/${name}/mcp/health${refresh ? '?refresh=1' : ''}`, undefined, { timeoutMs: 160000, retries: 0 }),
  mcpSave: (name: string, servers: McpServer[]) => call<McpSaveResult>('POST', `/projects/${name}/mcp`, { servers }, { timeoutMs: 130000 }),
  overrides: (name: string) => call<{ env: string; compose: string; effective_compose: string }>('GET', `/apps/${name}/overrides`),
  putOverrides: (name: string, o: { env: string; compose: string }) => call<AppView>('PUT', `/apps/${name}/overrides`, o),
  fileRoots: () => call<{ id: string; title: string; kind: string }[]>('GET', '/files/roots'),
  fileList: (root: string, path: string) => call<{ root: string; path: string; entries: { name: string; dir: boolean; size: number; modified?: string | null; text: boolean }[] }>('GET', `/files/${root}/list?path=${encodeURIComponent(path)}`),
  fileReadUrl: (root: string, path: string) => guardUrl(`${CORE}/files/${encodeURIComponent(root)}/read?path=${encodeURIComponent(path)}`),
  fileRead: async (root: string, path: string) => { const r = await fetch(api.fileReadUrl(root, path)); if (!r.ok) await loginGate(r); if (!r.ok) throw new Error(await r.text()); return r.text(); },
  fileWrite: (root: string, path: string, content: string) => call<void>('PUT', `/files/${root}/write?path=${encodeURIComponent(path)}`, { content }),
  fileUpload: async (root: string, path: string, file: File) => { const r = await fetch(guardUrl(`${CORE}/files/${root}/upload?path=${encodeURIComponent(path)}`), { method: 'POST', body: file }); if (!r.ok) await loginGate(r); if (!r.ok) throw new Error(await r.text()); },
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
  readme: async (name: string) => { const r = await fetch(guardUrl(`${CORE}/apps/${name}/readme`)); if (!r.ok) await loginGate(r); return r.ok ? r.text() : ''; },
  desktopSettings: () => call<any>('GET', '/settings/desktop'),
  putDesktopSettings: (v: unknown) => call<any>('PUT', '/settings/desktop', v),
};

export interface BackupConfig { enabled: boolean; hourly: number; daily: number; weekly: number; restic: boolean; restic_keep_daily: number; restic_keep_weekly: number; restic_keep_monthly: number; remote: string }
export interface DatasetInfo { name: string; mountpoint: string; used: number; snapshots: number; snapshots_used: number; last: number | null }
export interface BackupStatus { config: BackupConfig; datasets: DatasetInfo[]; restic_installed: boolean; restic_repo: string; restic_snapshots: number; restic_size: number; last: Record<string, any>; running: boolean }
export interface RestorePoint { snapshot: string; kind: string; created: number; path: string }

// ---- the "Agents" service's own views (cloudos-agents) ----
/** An owner's server: the core record plus what the core knows about the install. */
export interface HostView { name: string; note: string; addr: string; port: number; user: string; home: string; arch: string; os: string; hostname: string; agentd_version: string; status: 'new' | 'registered' | 'online' | 'offline' | 'disabled' | string; created_at: string; registered_at?: string | null; last_seen?: string | null; last_error?: string | null; llm_url?: string | null; env_file?: string; disabled: boolean; core_agentd_version: string; llm: string | null; install?: string; uninstall: string }
/** Memory of a running workspace as the core's pressure watch sees it: `state` drives the tree label, `last` — the "Inbox" card */
export interface MemoryProc { cmd: string; rss: number; procs?: number; age_secs: number; session?: string | null }
export interface MemoryAction { at: number; kind: 'killed' | 'stalled' | 'oom'; cmd: string; rss: number; procs?: number; age_secs: number; session?: string | null; stalled_secs: number; full60: number; limit: number; note?: string | null }
export interface WsMemory { used: number; limit: number; anon: number; full10: number; full60: number; state: 'ok' | 'tight' | 'stalled'; action: 'kill' | 'notify' | 'off'; top?: MemoryProc | null; last?: MemoryAction | null }
export interface WsProject { name: string; kind?: 'workspace' | 'host'; addr?: string | null; host_status?: string | null; description?: string | null; memory?: WsMemory | null; status: string; apps: { slug: string; url: string; display_name: string }[]; reachable: boolean; engines_v?: number; cost_today: number; sessions: SessionInfo[]; ptys: PtyInfo[]; hidden?: boolean;
  /** the host's wake of the workspace for the owner's word (the service names `workspace_wake` in its health): the switch "wake on
   *  a message" and a wake under way or held — the service's word, read through botInbox.ts `wakeOf` */
  wake?: unknown;
  /** what the service saw of the workspace's adapter last (its levels `bot_pause`, `bot_inbox`, `bot_host_limit`, `bot_account`,
   *  `bot_progress`, `bot_copies`, and when — `at`); null — it never saw it; absent — a service from before. Read through botAdapter.ts
   *  `adapterOf` */
  adapter?: unknown;
  /** `false` — the core does not pass the route of the workers' progress: no `bot_progress` frame comes for the workspace (the
   *  contract's changes); else null or absent */
  progress?: unknown }
export interface Workspaces { projects: WsProject[]; today: UsageTotals }
/** `cut` — not all of what is asked for is in `input`; `title`, `reason` — what the card says besides, in the platform's words and in the agent's; `options` — the
 *  answers an engine over ACP takes (an adapter from before it sends none of these) */
export interface PendingReq { request_id: string; tool_name: string; input: any; seq: number; kind?: string; suggestions?: any[] | null; cut?: boolean; title?: string; reason?: string; options?: { kind?: string }[] | null }
export interface InboxItem { project: string; session: SessionInfo; pending?: PendingReq[] }
/** "Inbox" cards of the memory watch: the last action in a workspace and a turn silent for hours */
export interface MemoryCard { key: string; project: string; kind: 'killed' | 'stalled' | 'oom'; at: number; cmd: string; rss: number; procs?: number; age_secs: number; stalled_secs: number; full60: number; limit: number; note?: string | null; session?: string | null; session_title?: string | null; live: boolean; can_kill: boolean }
export interface LongCard { key: string; project: string; session: SessionInfo; since: number; tool?: string | null }
/** A trouble of the server itself: the core's alerts — no fresh snapshot or copy (`since` — the last good one, null — there was none), the pool
 *  filling up, an update that did not take — and a list of the service that cannot be read (`record` — its key in agents.db). Seconds; `over` — it
 *  has passed, the card stays a day. A service from before sends none */
export interface ServerTrouble { key: string; kind: 'backup' | 'pool' | 'update' | 'unreadable'; what: string; first: number; over?: number | null;
  place?: 'local' | 'remote'; since?: number | null; error?: { at: number; text: string } | null;
  capacity?: number; backups?: boolean; stopped?: boolean; largest?: { name: string; used: number }[];
  taken_back?: boolean; build?: string | null; running?: string; record?: string }
/** `asks` — the bots' questions to the owner (read in botItems.ts `readAsks`); a service from before them sends none */
export interface Inbox { waiting: InboxItem[]; failed: InboxItem[]; done: InboxItem[]; memory?: MemoryCard[]; long?: LongCard[]; asks?: AskEntry[]; server?: ServerTrouble[]; today: UsageTotals;
  /** "Not delivered" of the host's inbox: the records of every bot not delivered, the newest first, each with its `key`, the bot's
   *  `name`, `avatar` and whether its workspace runs — read through botInbox.ts `undeliveredOf`; a service from before sends none */
  undelivered?: unknown[];
  /** the steps of the workflows that wait for the owner or fell (read in flowsLite.ts `readFlowCards`); a service from before them sends
   *  none */
  flows?: unknown[];
  /** the rooms of the bots that stand until the owner does something (read in roomsLite.ts `readRoomCards`); a service from before them sends none */
  rooms?: unknown[] }
export interface ModelPrice { input: number; output: number; cache_read: number; cache_write: number; context?: number; note?: string; source?: string; source_id?: string; synced_at?: number }
export interface PricesSync { at: number; source: string; models: number; updated: number; added: number; missing: string[] }
export interface PricesSyncResult { ok: boolean; at: number; source: string; models: number; updated: string[]; added: string[]; missing: string[] }
export interface ModelRow { id: string; agent: string; turns: number; input: number; output: number; cache_read: number; cache_create: number; cost_usd: number; price?: ModelPrice | null; /** of a voice sold by the minute */ minutes?: number }
export interface Route { id: string; kind: string; name: string; sub?: string; provider?: string; health: string }
export interface Limit { scope: string; per_day: number; action: string }
export interface Models { period_days: number; total: UsageTotals; by_day: UsageBucket[]; by_project: UsageBucket[]; routes: Route[]; models: ModelRow[]; prices_sync?: PricesSync | null; defaults: { claude: string; codex: string }; limits: Limit[]; project_defaults: Record<string, string> }
export interface ChatSearchCfg { kind: 'none' | 'searxng' | 'brave' | 'tavily'; url: string; key: string }
export interface ChatSettings { route: string; model: string; search: ChatSearchCfg }
export interface BrowserTab { id: string; url: string; title: string }
/** `copy` — the adapter can say what is selected on the page (`{kind: 'copy'}` of the socket); an adapter from before says nothing of it */
export interface BrowserStatus { installed: boolean; bin?: string | null; running: boolean; own: boolean; port: number; mcp: boolean; pages: BrowserTab[]; copy?: boolean }
export interface PreviewRoute { project: string; port: number; edge_port: number; url: string; created_at: string }
/** Browser in the session: per workspace — the dev server preview (and later the agent browser); off by
 *  default */
export interface BrowserPrefs { preview?: boolean; port?: number; agent?: boolean }
export interface AgentsSettings { prices: Record<string, ModelPrice>; browser?: Record<string, BrowserPrefs>; prices_sync?: PricesSync | null; prices_source?: string; defaults: { claude: string; codex: string }; limits: Limit[]; mail_paused?: boolean; chat?: ChatSettings; timezone?: string; brand?: string; mcp_brand?: boolean }
// agents (employees), routines and runs — the service's routines.rs; the scratch
// chat — chat.rs
export interface RunBrief { id: string; status: string; started_at: number; ended_at?: number | null; cost_usd: number; summary?: string | null; reason?: string | null; session?: string | null; project: string }
export interface AgentDef { id: string; name: string; brief: string; provider: string; model?: string | null; account?: string | null; workspace: string; mode: 'ask' | 'auto' | 'bypass'; effort?: string | null; rules?: { allow: string[]; deny: string[] }; memory: string; remember: boolean; place: string; can_mail: boolean; can_routine: boolean; memory_budget: number; reflect: boolean; skills: string[]; reflected_at?: number | null; created_at: number; updated_at: number; routines?: number; last_run?: RunBrief | null }
export interface Trigger { kind: 'schedule' | 'webhook' | 'event' | 'manual'; cron: string; event: string; contains: string }
/** The common form of a schedule, as the service and the app's module of shared logic name it (shared/src/cron.rs
 *  `Form::fields`); `other` — shown as written. */
export type CronForm = { kind: 'daily' | 'weekdays' | 'weekend'; hour: number; minute: number } | { kind: 'hourly'; minute: number } | { kind: 'every_minutes' | 'every_hours'; n: number } | { kind: 'other' };
export interface Routine { id: string; name: string; agent: string; prompt: string; trigger: Trigger; budget: { run_usd: number; day_usd: number }; notify: 'ask_error' | 'always' | 'never'; enabled: boolean; mode?: '' | 'ask' | 'auto' | 'bypass'; retries?: boolean; overlap?: 'skip' | 'parallel'; on_question?: 'wait' | 'deny'; token: string; /** the webhook is signed — a service from before has no field */ signed?: boolean | null; created_at: number; updated_at: number; last_run_at?: number | null; last_status?: string | null; agent_name?: string; workspace?: string; schedule_text?: string; schedule_form?: CronForm; next_at?: number | null; last?: RunBrief | null }
export interface Run extends RunBrief { routine?: string | null; routine_name?: string | null; agent: string; agent_name: string; trigger: string; prompt?: string | null; from_agent?: string | null; reply_to?: string | null; hops?: number; attempt?: number; retry_at?: number | null; retry_of?: string | null; kind?: string | null }
/** Skill from the service catalog (skills.rs): a repeatable procedure; source — user |
 *  agent:<id>. */
export interface Skill { name: string; description: string; body: string; source: string; created_at: number; updated_at: number; agents?: string[] }
// simple chat (simplechat.rs): conversations directly over the provider API through the core's routes, incognito
// in the service memory
export interface ChatTools { search: boolean; fetch: boolean }
export interface SimpleChat { id: string; kind: 'simple'; title: string; route: string; model: string; system: string; tools: ChatTools; incognito: boolean; created_at: number; updated_at: number; cost_usd: number; tokens_in: number; tokens_out: number; messages: number; expires_at?: number }
export interface ChatAttachment { file: string; name: string; mime: string; size: number; text?: string }
export interface ChatPreset { id: string; name: string; text: string }
export interface ChatToolUse { name: string; args: Record<string, unknown>; result: string; ok: boolean }
export interface ChatMessage { id: string; chat: string; seq: number; role: 'user' | 'assistant'; text: string; attachments: ChatAttachment[]; tools: ChatToolUse[]; tokens_in: number; tokens_out: number; cost_usd: number; created_at: number; error?: string | null }
export interface ChatModel { id: string; name: string; context?: number | null; price_in?: number | null; price_out?: number | null; vision?: boolean | null; tools?: boolean | null; provider?: string; provider_title?: string; vendor?: string | null; kind?: ModelKind; family?: string }
/** Models by provider in the order the server returned (the Claude Code and Codex subscriptions first); within — newer
 *  on top. */
/** Gate/route models by channel; `all` keeps the non-chat kinds (speech, images, special previews) that the chat menus hide
 *  by default. Inside a channel the models are ordered by family (newest version first, by the core's `family`), then by name. */
export function byProvider<T extends { id: string; name?: string | null; provider?: string; provider_title?: string; kind?: string; family?: string }>(list: T[], all = false): { key: string; title: string; models: T[] }[] {
  const groups = new Map<string, { key: string; title: string; models: T[] }>();
  for (const m of list) { if (!all && (m.kind ?? 'chat') !== 'chat') continue; const k = m.provider ?? 'other'; if (!groups.has(k)) groups.set(k, { key: k, title: m.provider_title ?? k, models: [] }); groups.get(k)!.models.push(m); }
  for (const g of groups.values()) g.models.sort((a, b) => familyRank(b.family) - familyRank(a.family) || (a.family ?? '').localeCompare(b.family ?? '') || (b.name ?? b.id).localeCompare(a.name ?? a.id, undefined, { numeric: true }));
  return [...groups.values()];
}
/** The version number at the end of a family name ("Gemini 3.8" → 3.8); families without one sort last. */
export function familyRank(family?: string | null): number { const v = parseFloat((family ?? '').split(' ').pop() ?? ''); return Number.isFinite(v) ? v : -1; }
/** Models of one channel split by family, in the channel's order; a channel with few models gets a single unnamed family. */
export function byFamily<T extends { family?: string }>(models: T[], minForSplit = 7): { family: string; models: T[] }[] {
  if (models.length < minForSplit) return [{ family: '', models }];
  const out: { family: string; models: T[] }[] = [];
  for (const m of models) { const f = m.family ?? ''; const last = out[out.length - 1]; if (last && last.family === f) last.models.push(m); else out.push({ family: f, models: [m] }); }
  return out;
}
/** Words after the vendor that are a size, a speed or a generic label, not a product line (the core's `TIER_WORDS`). */
const TIER_WORDS = ['flash', 'pro', 'lite', 'mini', 'ultra', 'max', 'fast', 'plus', 'turbo', 'chat', 'large', 'medium', 'small', 'high', 'low'];
/** The family of a model id, as the core computes it (gateauth.rs `model_family` — change both): the vendor word(s) and the
 *  first version — "gemini-3.8-flash-high" → "Gemini 3.8", "devin/gpt-5-4" → "GPT 5.4", "claude-fable-5-1" → "Claude Fable 5.1".
 *  A word between a known vendor and the version names a product line of its own unless it is a tier: "gpt-image-2.5" →
 *  "GPT Image 2.5", "gemini-omni-1.1-flash" → "Gemini Omni 1.1", "grok-imagine-video" → "Grok Imagine". */
export function familyOf(id: string): string {
  const base = (id.split('/').pop() ?? id).toLowerCase();
  const segs = base.split(/[-_]/).filter(Boolean);
  const words: string[] = []; let version: string | null = null;
  for (let i = 0; i < segs.length; i++) {
    const seg = segs[i];
    if (/^\d[\d.]*$/.test(seg)) { if (/^\d{4,}$/.test(seg)) break; version = seg; const next = segs[i + 1]; if (!seg.includes('.') && next && /^\d{1,2}$/.test(next)) version = `${seg}.${next}`; break; }
    if (seg === 'latest' || seg === 'preview') break;
    if (words.length < 2) words.push(seg);
  }
  if (!words.length) return 'Other';
  const cap = (w: string) => (w === 'gpt' ? 'GPT' : w === 'glm' ? 'GLM' : w === 'oss' ? 'OSS' : w === 'tts' ? 'TTS' : w === 'o' ? 'o' : w.charAt(0).toUpperCase() + w.slice(1));
  const known = ['gemini', 'gpt', 'grok', 'kimi', 'qwen', 'glm', 'deepseek', 'mistral', 'llama', 'o'].includes(words[0]);
  const line = words.length === 2 && /^[a-z]+$/.test(words[1]) && !TIER_WORDS.includes(words[1]);
  const name = words.length === 1 || (known && !line) ? cap(words[0]) : `${cap(words[0])} ${cap(words[1])}`;
  return version ? `${name} ${version}` : base.includes('latest') ? `${name} latest` : name;
}
/** Models the chat menus hide by default (everything that is not a chat model), with their kind. */
export function specialModels<T extends { kind?: string }>(list: T[]): T[] { return list.filter(m => (m.kind ?? 'chat') !== 'chat'); }
export interface ChatRoute { id: string; kind: 'gate' | 'key'; title: string; provider: string; host: string; models: ChatModel[]; error?: string }
export interface ChatRoutes { routes: ChatRoute[]; defaults: { route?: string | null; model?: string | null }; search: { ready: boolean; kind: string } }
export type ChatEvent = { kind: 'user'; message: ChatMessage } | { kind: 'delta'; text: string } | { kind: 'tool_start'; name: string; args: Record<string, unknown> } | { kind: 'tool'; name: string; args: Record<string, unknown>; result: string; ok: boolean } | { kind: 'done'; message: ChatMessage; chat: SimpleChat } | { kind: 'error'; error: string; message?: ChatMessage; chat?: SimpleChat };
export interface ChatStatus { project: string; exists: boolean; status: string; reachable: boolean; sessions: SessionInfo[]; cost_today?: number; busy: boolean; error?: string }
/** `bot_notify`: a bot calls the owner; `server`: the server's troubles — a service from before has no such key, and its switch is not offered */
export interface PushPrefs { permission: boolean; done: boolean; error: boolean; limit: boolean; memory: boolean; bot_notify?: boolean; server?: boolean }
export interface PushSub { endpoint: string; host: string; tail: string; ua: string; created_at: number; last_ok: number; fails: number }
export interface PushInfo { public_key: string; subscriptions: PushSub[]; count: number; prefs: PushPrefs }
export interface SharePayload { title: string; text: string; url: string; files: { name: string; type: string; size: number; data: string }[]; at: number }
/** Conversations by voice: the owner's switch, the minutes a day, the seconds of silence that end one, the seconds talked today, the one
 *  that goes on */
/** `live` — the owner's word for the voice through the gate, `voice` — the one the chats that are no bots' have there ('' — the model's own), `voices` — the names
 *  there are; a service of before has none of them */
export interface TalkSettings { on: boolean; live?: boolean; voice?: string; voices?: string[]; minutes: number; silence: number; used: number; active: { ws: string; session: string; device: string } | null }
export interface VoiceProvider { model: string; base: string; default_base: string; has_key: boolean; key_tail: string; tts_model?: string; tts_voice?: string; stream_model?: string }
export interface VoiceSettings { provider: 'elevenlabs' | 'openai'; language: string; ready: boolean; model: string; stream?: boolean; stream_model?: string; stream_models?: { elevenlabs: string[]; openai: string[] }; elevenlabs: VoiceProvider; openai: VoiceProvider; models: { elevenlabs: string[]; openai: string[] }; tts?: { model: string; voice: string; max_chars: number; models: { elevenlabs: string[]; openai: string[] }; openai_voices: string[]; default_voice?: { elevenlabs: string | null; openai: string } } }
/** Read-aloud provider voice: ElevenLabs — from /v1/voices, OpenAI — the built-in list */
export interface TtsVoice { id: string; name: string; desc?: string; category?: string | null }
export interface VoiceProviderPatch { model?: string; base?: string; key?: string; clear?: boolean; tts_model?: string; tts_voice?: string; stream_model?: string }
export interface VoicePatch { provider?: 'elevenlabs' | 'openai'; language?: string; elevenlabs?: VoiceProviderPatch; openai?: VoiceProviderPatch; stream?: boolean }
export interface VoiceCheck { ok: boolean; provider: string; tier?: string | null; used?: number | null; limit?: number | null; reset_unix?: number | null; models?: number; stt_models?: string[] }
export interface VoiceResult { text: string; language?: string | null; ms: number; provider: string; model: string }
/** Service API: GET — the same three retries and per-attempt limit as for the core; the rest — no retries and no
 *  limit
 * (audio upload, read-aloud and the simple chat stream take long by nature) */
/** A call of the service's own routes (OWN); exported for the bot panel's module (botContext.ts) */
/** (`outlives` — the request goes on when the page is shut: what was read) */
export async function own<T>(method: string, path: string, body?: unknown, outlives = false): Promise<T> {
  let r: Response | undefined;
  const url = guardUrl(`${OWN}${path}`);
  const retries = method === 'GET' ? 3 : 0;
  for (let attempt = 0; ; attempt++) {
    const ctl = method === 'GET' ? new AbortController() : undefined;
    const timer = ctl ? setTimeout(() => ctl.abort(), GET_TIMEOUT) : undefined;
    try {
      // (a piece of a file goes as it is)
      const raw = body instanceof Blob;
      r = await fetch(url, { method, headers: { [LANG_HEADER]: lang.lang, ...(raw ? { 'Content-Type': 'application/octet-stream' } : body ? { 'Content-Type': 'application/json' } : {}) }, body: raw ? body : body ? JSON.stringify(body) : undefined, cache: 'no-store', signal: ctl?.signal, ...(outlives ? { keepalive: true } : {}) });
      break;
    } catch {
      if (attempt >= retries || (typeof navigator !== 'undefined' && navigator.onLine === false)) throw new OfflineError();
      await new Promise(res => setTimeout(res, 1200 * (attempt + 1)));
    } finally { if (timer) clearTimeout(timer); }
  }
  // the status goes along: a missing route of an older service (404) and a refusal about one field (400, 409) are told apart; so does
  // the field a refusal names (`field` — the name of the record's field), when it names one (a setting of a nested field is named
  // through a dot — `memory.flush_pct`, `access.selected`) (a refusal of the bot's pause, of "Stop everything" and of the end of a wait
  // says which side is from before — `why: "adapter"` or `"core"`; a short word, else none) (a refusal of the host's inbox may carry
  // more than words — "already repeated" the new record (`inbox`), an answer recorded and not delivered (503) its record and the item:
  // the parsed object goes along as `body`, read within bounds by the caller)
  if (!r.ok) await loginGate(r);
  if (!r.ok) { let m = `HTTP ${r.status}`; let field: string | undefined; let why: string | undefined; let body: Record<string, unknown> | undefined; try { const j = await r.json(); if (j && typeof j === 'object' && !Array.isArray(j)) body = j; m = j.error ?? m; if (typeof j.field === 'string' && /^[a-z_]{1,40}(\.[a-z_]{1,40})?$/.test(j.field)) field = j.field; if (typeof j.why === 'string' && /^[a-z_]{1,20}$/.test(j.why)) why = j.why; } catch {} throw Object.assign(new Error(m), { status: r.status }, field ? { field } : {}, why ? { why } : {}, body ? { body } : {}); }
  const t = await r.text(); return (t ? JSON.parse(t) : undefined) as T;
}
/** Workspace bots: the record the service keeps. `avatar` is `face:<face>:<color>[:<backdrop>[:<accessory>]]` (bots.ts
 *  parseAvatar) or `image:<hash>`; budgets of `0` mean no limit; empty `model` / `effort` — the defaults. `agent` — the
 *  engine of its chat (any engine of the workspace that carries a bot); `account` — an account's id, `gate` (the project's
 *  gate, no account) or empty (the pool: the core's choice, as for an ordinary conversation). */
export interface Bot { id: string; workspace: string; name: string; slug: string; avatar: string; /** the voice he speaks with in a conversation; none — the model's own */ voice?: string; role: string; /** the template it was made from (botTemplates.ts) */ template?: string; place: string; agent: string; model: string; effort: string; account: string; mode: 'dispatcher' | 'full'; max_workers: number; budget_task_usd: number; budget_day_usd: number; worker_model: string; worker_effort: string; worker_mode: 'ask' | 'auto'; chat_session: string | null; memory: BotMemoryOptions;
  /** which conversations of its workspace the bot sees and whether it writes to them; absent in a record of an older
   *  service — the defaults (`BOT_ACCESS_DEFAULTS` in botContext.ts) */
  access?: BotAccess;
  /** the conversations the owner opened next to the common chat, in the order they were opened (a thread; the owner reads
   *  "chat"), and how many of the bot's conversations may be in a turn at once (1–8); absent in a record of an older
   *  service — none, 2 (`botThreads.ts`) */
  threads?: BotThread[]; max_threads?: number;
  /** what one conversation of the bot may spend without the owner's word (0–1000 $, 0 — no limit); absent in a record
   *  made before it — no limit; a service names `thread_budget` in its health when it knows the field */
  budget_thread_usd?: number;
  /** the engines the bot gives work to: ids of the six, each once, the first the default; absent in a record of a service
   *  from before — Claude Code only; a service names `worker_engines` in its health when it knows it */
  worker_engines?: string[] | null;
  /** a worker on any engine installed in the workspace: then `worker_engines` is only the owner's order — its first the engine a
   *  worker gets when the bot names none; absent in a record made before it — false (the list alone); a service names `worker_any`
   *  in its health when it knows it */
  worker_any?: boolean | null;
  home: string; created_at: number; updated_at: number;
  /** the owner's pause of the bot: `paused` — true, else no field; when (ms) and by what — "Pause" (`owner`) or "Stop
   *  everything" (`stop_all`). The form does not change them; a service names `bot_pause` in its health when it knows them.
   *  Read through botPause.ts `pauseOf` */
  paused?: boolean | null; paused_at?: number | null; paused_by?: string | null;
  /** the core's verdict on the spending of the bot's workspace (not kept in the record — the service's latest answer of the core): `{stop,
   *  reason, left?, at}`; and what came of the bot's last new sign-in for its open conversations (also the answer of an edit that changed
   *  `account`). Absent — not known, or a service from before. Read through botLimits.ts `spendOf`, `switchOf` */
  host_limit?: unknown; account_switch?: unknown; engine_switch?: unknown;
  /** the owner's switches of the bot's requests (`notify`, `jobs`, `threads`; each true unless the owner turned it off) — a service
   *  names `bot_requests` in its health when it has them; read through botRequests.ts `switchesOf` */
  requests_allowed?: unknown }
/** A conversation of a bot open next to its common chat: the session of the workspace it is (an id the workspace gave), its kind (`chat`
 *  — the owner's; others come later), when it was opened (Unix seconds). Its title is the session's own. One the bot opened itself —
 *  `by: "bot"`, the conversation it was opened from (`from`), the task it was asked to move (`item`), and its first turn while it has
 *  not reached the engine (`first`, `first_why`); one the owner opened has none of them */
/** (`kind: "room"` — the bot's place in a room, `room` — which one: botThreads.ts `roomChats`; the owner never sees it among the bot's chats) */
export interface BotThread { session: string; kind: string; created_at: number; by?: 'bot'; from?: string; item?: number; first?: string; first_why?: string; room?: string }
/** What a create or an edit sends: the changeable fields, and the personality text (`soul`, never stored in the record).
 *  `memory` and `access` may name some of their fields only — the others stay as they are (`access.selected` is replaced
 *  whole). */
export type BotBody = Partial<Pick<Bot, 'workspace' | 'name' | 'avatar' | 'voice' | 'role' | 'place' | 'agent' | 'model' | 'effort' | 'account' | 'mode' | 'max_workers' | 'max_threads' | 'budget_task_usd' | 'budget_thread_usd' | 'budget_day_usd' | 'worker_model' | 'worker_effort' | 'worker_mode' | 'worker_engines' | 'worker_any'>> & { soul?: string; /** (a new bot alone) its template and the jobs it is made with */ template?: string; jobs?: { name: string; text: string; schedule: string; enabled: boolean }[]; memory?: Partial<BotMemoryOptions>; access?: Partial<BotAccess>; requests_allowed?: Partial<Record<'notify' | 'jobs' | 'threads', boolean>> };
/** `GET/PUT /bots/{id}/memory` (the older shape, answered through agentd). `limit` is the personality's;
 *  `limits` has each text's. */
export interface BotMemory { soul: string; owner?: string; memory: string; limit: number; limits?: Record<BotTextName, number>; home: string }

/** The memory options of a bot: one switch each, on the panel and in the bot's settings. Defaults: diary on for 90 days;
 *  sleep on, at night at 03:00 (or when idle with the memory 70 % full), the cheap model, applied at once; records about
 *  the owner without asking; the bot may propose lines for the personality and compress its memory in the conversation;
 *  tell in the chat, not in the channel; the memory in the owner's language. */
export interface BotMemoryOptions { diary: boolean; diary_days: number; sleep: boolean; sleep_when: 'night' | 'idle'; sleep_hour: number; sleep_idle_pct: number; sleep_model: string; sleep_apply: 'auto' | 'ask'; owner_approval: boolean; propose_soul: boolean; compress_in_chat: boolean; notify_chat: boolean; notify_channel: boolean; language: 'owner' | 'en';
  /** `flush` — once the context is `flush_pct` % full (50–90), the bot writes down what matters in one short turn before the
   *  engine compacts the conversation; `screen` — an entry of the bot that reads as an instruction or a command to send
   *  data out waits for the owner. Defaults: on, 75, on; a record without them reads so. */
  flush: boolean; flush_pct: number; screen: boolean }
/** Which conversations of its workspace the bot sees: `all` — every one, `selected` — only the ids in `selected` (a white
 *  list: a new conversation stays hidden until the owner ticks it); `write` — it may write to and stop a conversation it
 *  did not start. Its own workers and chats it sees whatever the choice. Defaults: all, none ticked, no writing. */
export interface BotAccess { conversations: 'all' | 'selected'; selected: string[]; write: boolean }
/** The three texts of the bot's home by their names in the routes: `SOUL.md`, `OWNER.md`, `MEMORY.md`. */
export type BotTextName = 'soul' | 'owner' | 'memory';
/** What the bot reads, block by block. */
/** `items` — the note of the bot's tasks the platform adds to the message a turn starts with */
/** `recap` — the retelling the chat's engine was given of what was said before it, or while it was not there */
/** `rooms` — the owner's instructions for all bots of a room, an item for each room he is in that has them; the service adds it to the adapter's answer */
export type BotSourceKey = 'identity' | 'soul' | 'owner' | 'memory' | 'rules' | 'abilities' | 'project' | 'servers' | 'diary' | 'conversations' | 'items' | 'recap' | 'rooms' | 'voice';
/** Whether a source is in force in the chat. `current` — the chat runs on it as it is (since the snapshot `since`);
 *  `changed` — changed after that (`changed_at`, `lines_after` changes of its file), in force with a new chat or after a
 *  compaction — `waits_for: 'restart'` when the running process was started before the change, so a compaction alone will
 *  not bring it; `not_started` — the chat has not made its first request yet (or there is no chat): the next start takes
 *  it; `unknown` — the chat began before the snapshots were kept; `n/a` — not a part of the start text. */
export interface BotInForce { state: 'current' | 'changed' | 'not_started' | 'unknown' | 'n/a'; since?: number | null; changed_at?: number | null; lines_after?: number | null; waits_for?: 'compaction' | 'restart' }
/** An item of `abilities` (`bot` — a tool of the bot, `allowed` / `denied` — the built-in tools; `*` — all), of
 *  `project` (an instruction file the engine reads itself), of `servers` (an MCP server of the chat), of `diary` (a day). */
export type BotSourceItem =
  | { kind: 'bot' | 'allowed' | 'denied'; name: string; about?: string }
  | { path: string; scope: 'project' | 'user'; read: 'start' | 'demand'; chars: number; text: string; cut: boolean; modified_at: number | null }
  | { name: string; transport: string; from: 'bot' | 'workspace'; brand?: boolean }
  | BotDiaryDay
  | BotConversationItem
  | BotRoomItem;
/** An item of `rooms`: the room, its name, its instructions */
export interface BotRoomItem { room: string; name: string; text: string }
/** A conversation of the bot's workspace: its title, engine, state, who started it and when it was last active (ms);
 *  `selected` — ticked for "Only selected". All conversations of the workspace but this bot's chats and workers, the
 *  ticked ones first, then by activity, at most 500. */
export interface BotConversationItem { id: string; title: string; engine: 'claude' | 'codex' | 'antigravity' | string; status: 'working' | 'waiting' | 'idle' | 'stopped'; started_by: 'owner' | 'bot' | 'other_bot' | 'routine'; updated_at: number; selected: boolean }
export interface BotSource {
  key: BotSourceKey; writer: 'you' | 'bot' | 'system' | 'engine' | 'owner_agents'; read: 'start' | 'demand' | 'turn';
  /** `~/…` of the file, null — not a file */
  file: string | null; text: string | null; chars: number | null; limit: number | null; editable: boolean;
  /** false — switched off (the diary): the block stays, with a word that it is off */
  enabled: boolean;
  /** the part's share of the start text, % (only the parts of it) */
  share_pct: number | null; in_force: BotInForce; items?: BotSourceItem[];
  /** soul / owner / memory: over its limit (an old text, a hand edit), and how many entries */
  over?: boolean; entries?: number;
  /** abilities: the mode; servers: only the bot's own server (a dispatcher); diary: days kept; project: what cannot be shown
   *  (its `chars` — the files read at the start; the `demand` ones are read when the bot opens files under them) */
  mode?: 'dispatcher' | 'full'; strict?: boolean; keep_days?: number; engine_prompt?: string;
  /** conversations: the access as the adapter applies it (`in_force` — about the write rule the chat started with); all
   *  conversations of the workspace but the bot's own (`total`), how many the bot sees (`visible`), at work, waiting
   *  for the owner, and the bot's own workers (always visible to it) */
  access?: Pick<BotAccess, 'conversations' | 'write'>; total?: number; visible?: number; working?: number; waiting?: number; own_workers?: number;
}
/** A change of a text: numbers and the bot's or the owner's own words, no phrases of the adapter. `by` — the bot, the owner,
 *  the sleep, or `outside`: the file was changed past the application (any program of the workspace may write it; the
 *  adapter notices it when it reads the text and records it, undoing nothing). `line` — the entry added, written instead
 *  (`replace`) or taken out (`forget`), the line of an accepted proposal; `old` — what a `replace` replaced; `restored_from`
 *  / `to` — the entry a `restore` brought back and which side of it; `added` … `removed` — a sleep's operations. Old entries
 *  have no `file` and `by` (the memory, the bot). */
export interface BotHistoryEntry {
  ts: number; file: BotTextName; by: 'bot' | 'owner' | 'sleep' | 'outside';
  /** `release` — an entry the screening held, written as it was by the owner (`by: 'owner'`) */
  op: 'remember' | 'replace' | 'forget' | 'rewrite' | 'edit' | 'restore' | 'accept' | 'release' | 'sleep' | string; session: string | null;
  before_chars: number; after_chars: number; before_entries: number; after_entries: number; has_before: boolean; has_after: boolean; line: string | null;
  old?: string | null; restored_from?: number | null; to?: 'after' | 'before' | null; proposal?: string | null;
  added?: number; merged?: number; replaced?: number; removed?: number;
}
export interface BotHistoryCounts { soul: number; owner: number; memory: number }
/** A line of the diary: `id` (= `ts`, unique; the sleep refers to lines by it), `origin` — the owner's words in the bot's
 *  chat, a worker's result, the bot's note, the adapter itself; `kind` — what the adapter's line is about; `ref` — a
 *  conversation (a worker or the chat), a history entry (its `ts`) or a proposal (its id); `data` — the fields of its kind
 *  (`BotDiaryData`); `text` — the line as the model reads it (English for the adapter's lines). */
export interface BotDiaryLine { id: number; ts: number; day: string; origin: 'owner' | 'worker' | 'self' | 'system'; kind: string | null; ref: string | null; data: BotDiaryData | null; text: string }
/** `data` of a diary line by its `kind` (the appendix) */
export type BotDiaryData =
  | { title: string; cost_usd?: number; waiting_for?: string }
  | { scope: 'task'; spent_usd: number; budget_usd: number; title: string } | { scope: 'day'; budget_usd: number }
  | { file: BotTextName; by: BotHistoryEntry['by']; op: string; ts: number }
  | { changes: { key: string; from: unknown; to: unknown }[] }
  | { id: string; kind: 'soul' | 'owner'; by?: BotProposal['by'] }
  | BotSleepCounts & { result: BotSleepResult; proposals: number; cost_usd: number; reason?: string | null }
  /** `context_flush` — what was written before compaction (entries to the memory, notes to the diary); `flush_skipped` —
   *  nothing, and why; `write_held` — an entry held by the screening (`text` — the entry, secrets masked; the line's own
   *  text only says that one was held); `write_released` — written with the owner's consent (`ts` — its history entry);
   *  `write_dropped` — declined by the owner */
  | { pct: number; added: number; notes: number } | { reason: 'budget' | 'failed'; pct: number; again?: boolean }
  | { id: string; kind: 'memory' | 'owner'; reason: 'instruction' | 'exfil'; turn: 'owner' | 'other'; text?: string }
  | { id: string; kind: 'memory' | 'owner'; ts: number | null; text?: string } | { id: string; kind: 'memory' | 'owner'; text?: string }
  | Record<string, never>;
export interface BotDiaryDay { day: string; lines: number; bytes: number }
/** A line waiting for the owner: for the personality (always), or for the owner profile (`owner_approval`); the sleep's
 *  suggestions for either arrive the same way (`by: 'sleep'`, `sources` — the diary lines it made them of). */
export interface BotProposal { id: string; kind: 'soul' | 'owner' | 'memory'; text: string; why: string; at: number; by: 'bot' | 'owner' | 'sleep'; session?: string | null; sources?: number[];
  /** `held` — an entry of the bot's `remember` the screening held instead of writing it: `kind` is where it was to go
   *  (`memory` or `owner`), `text` has its secrets masked, `why` is empty, `turn` — whose turn it came in. `reason` — what
   *  it looks like; a personality proposal the screening flagged is an ordinary one with `reason`. The owner decides through
   *  the proposal routes: accept writes it as it is (history `op: 'release'`), reject drops it. */
  held?: boolean; reason?: 'instruction' | 'exfil'; turn?: 'owner' | 'other' }
/** The write before compaction: the switch and threshold the adapter applies, when the event went out in this cycle (milliseconds; null — not yet, until
 *  the next compaction), and the last run — when, at what fill, how many entries went to the memory and how many notes to the diary. Absent — an adapter
 *  without it. */
export interface BotFlush { enabled: boolean; pct: number; sent: number | null; last: { at: number; pct: number; added: number; notes: number } | null }
/** The sleep: the operations of a run, what became of it, and the result waiting for the owner */
export interface BotSleepCounts { added: number; merged: number; replaced: number; removed: number }
export type BotSleepResult = 'applied' | 'pending' | 'rejected' | 'failed' | 'nothing';
/** What a sleep left out of the model's answer: operations over one sleep's limit, entries without room, operations and
 *  proposals against the rules, and `screened` — operations and proposals the screening skipped; `why` — the first
 *  reasons in the adapter's words. A record from before a field has none of it. */
export interface BotSleepLeft { cap: number; full: number; rule: number; proposals: number; screened?: number; why?: string[] }
export interface BotSleepRun extends BotSleepCounts { at: number; result: BotSleepResult; why: 'night' | 'idle' | 'owner'; reason: string | null; proposals: number; proposals_refused?: number; lines: number; cost_usd: number; model: string | null; left?: BotSleepLeft }
export interface BotSleepPending extends BotSleepCounts { at: number; before: string; after: string; before_chars: number; after_chars: number; before_entries: number; after_entries: number; proposals: { kind: 'soul' | 'owner'; text: string; why: string; sources: number[] }[]; lines: number; cost_usd: number; left?: BotSleepLeft }
/** `next_at` — the next night's sleep in Unix seconds (the service fills it by the owner's time zone; null — idle or off) */
export interface BotSleep { available: boolean; enabled: boolean; last: BotSleepRun | null; pending: BotSleepPending | null; next_at: number | null; error: string | null }
/** `POST /bots/{id}/sleep` ("Sort out now"): what the run did; `line` — the line that went to the chat and the channels */
export interface BotSleepAnswer extends BotSleepCounts { result: BotSleepResult; proposals: number; entry?: BotHistoryEntry; pending?: BotSleepPending; reason?: string | null; cost_usd: number; line: string }
/** `GET /bots/{id}/context`: everything the bot's panel shows. `prompt.of` — `running`: the snapshot the chat runs on
 *  (taken at its first request and at each compaction); `next`: what a new chat would start with (`known: false` — the
 *  chat began before the snapshots were kept). `parts` are UTF-16 offsets into `text`. */
export interface BotContext {
  bot: { id: string; name: string; workspace: string; mode: 'dispatcher' | 'full'; model: string | null; effort: string | null; home: string;
    /** the engine of the chat, how its start text reaches it, the rules file it is kept in (`~/…`, null — none), how the
     *  bot's tools are called, what the bot does not have there; absent — an adapter from before (Claude Code) */
    engine?: string; delivery?: BotDelivery; rules_file?: string | null; tools?: 'mcp' | 'command'; lacks?: BotLack[] };
  now: { chat_session: string | null;
    /** the conversation this answer is about (`GET …/context?thread=`; without it — the common chat), how many of the bot's
     *  conversations may be in a turn at once, how many are, how many wait for a slot; absent — an adapter from before */
    thread?: string | null; max_threads?: number; threads_in_turn?: number; threads_waiting?: number;
    /** how many of them the budget of a conversation holds — counted in `threads_waiting` too; absent — an adapter from
     *  before */
    threads_held?: number;
    running: boolean; status: SessionInfo['status'] | null; process_started_at: number | null; snapshot_at: number | null;
    /** what the session already knows of its context: `engine` — the engine's own count with its categories, `usage` — the
     *  last answer's request against the window; null — no answer yet */
    context_pct: number | null; context: { used: number; window: number; pct: number; compact_at: number | null; categories: { name: string; tokens: number }[]; source: 'engine' | 'usage'; at: number } | null;
    spend_day_usd: number; budget_day_usd: number; workers_active: number; workers_total: number; max_workers: number;
    /** what the day's number is made of (absent — an adapter from before the estimate): the part of `spend_day_usd`
     *  that is an estimate by tokens — the engine named no price; the models whose turns are in no sum — no row in the
     *  price table, or no tokens from the engine either; whether the adapter has a price table: `partial` — a part of the
     *  service's (the whole did not fit the settings file: the rows of the bot's own models first), `none` — its settings
     *  name no prices, `omitted` — the service left its table out of the file (not even the bot's own rows fitted) */
    spend_day_est_usd?: number; spend_day_unpriced?: string[]; spend_day_no_usage?: string[]; spend_prices?: 'table' | 'partial' | 'none' | 'omitted' };
  sources: BotSource[];
  prompt: { of: 'running' | 'next'; known: boolean; at: number | null; reason: 'first_request' | 'compaction' | 'engine_switched' | 'new_conversation' | null; text: string; chars: number; parts: { key: 'identity' | 'soul' | 'owner' | 'memory' | 'rules'; from: number; to: number }[];
    /** how this text reached the engine (running) or will reach it (next) */
    delivery?: BotDelivery };
  options: BotMemoryOptions; proposals: BotProposal[]; proposals_error: string | null;
  history_tail: BotHistoryEntry[]; history_counts: BotHistoryCounts; diary_tail: BotDiaryLine[]; sleep: BotSleep;
  /** absent — an adapter without the write before compaction and the screening (then `options` lacks `flush`,
   *  `flush_pct`, `screen`, the sleep's `left` lacks `screened`, `proposals` has no held entries) */
  flush?: BotFlush | null;
  /** the bot's conversations, the common chat first, then the open ones in the order they were opened; absent — an
   *  adapter from before */
  threads?: BotThreadView[];
}
/** A conversation of a bot as "bot context" tells it. `common` — the common chat; `shown` — the one this answer is about;
 *  `exists: false` with `state: 'missing'` — the settings name a session the workspace does not have (then `title`, `status`,
 *  `updated_at`, `context_pct` are null). `state` — one word: `working` (a turn, or the engine's background tasks after it),
 *  `waiting` (the bot waits for the owner's answer), `waiting_slot` (its messages wait for one of the bot's slots),
 *  `waiting_budget` (what it spent without the owner's word reached its budget — the bot's events wait for the owner),
 *  `waiting_wake` (at rest or stopped, a wait will wake it), `idle`, `stopped` (no process; a message starts it), `missing`.
 *  `in_turn` — counted in `max_threads`; `workers` / `workers_active` — the workers it started and how many of them work.
 *  `created_at` — seconds, `updated_at` — milliseconds. `budget` — while the bot has a budget of its conversations: what this
 *  one spent without the owner's word, the limit, the turns no price was found for (not in the sum). */
export interface BotThreadView { session: string; kind: string; common: boolean; shown: boolean; exists: boolean; title: string | null;
  state: 'working' | 'waiting' | 'waiting_slot' | 'waiting_budget' | 'waiting_wake' | 'idle' | 'stopped' | 'missing' | string; status: SessionInfo['status'] | null; alive: boolean; in_terminal: boolean;
  in_turn: boolean; waits_for: string | null; queued: number; workers: number; workers_active: number; created_at: number | null; updated_at: number | null; context_pct: number | null;
  budget?: { spent_usd: number; budget_usd: number; unpriced_turns: number } | null;
  /** when a wait wakes it, ms — as its record's `wait_until`: null while the wake waits in its queue; absent — an
   *  adapter from before */
  wait_until?: number | null;
  /** when the usage limit of its account lets it go on, ms; null — none, or the chain ended (`state: "waiting_limit"`) */
  limit_until?: number | null }
/** Notification channels. Secrets are write-only: a channel comes back with the bot's name, the host and a tail of the
 *  address — never with the token or the address itself. */
export type NotifyBinding = { id: string; channel: string; scope: 'session' | 'workspace' | 'routine' | 'all'; project: string; session: string; routine: string; when: 'once' | 'always'; content: 'fact' | 'brief' | 'full'; reports: boolean; away_only: boolean; created_at: number };
export type NotifyKind = 'telegram' | 'slack' | 'slack_bot' | 'slack_app' | 'discord' | 'webhook';
export type NotifyChannel = { id: string; kind: NotifyKind; name: string; enabled: boolean; bot: string; chat_title: string; chat_linked: boolean; protect: boolean; buttons: boolean; slack_channel: string; host: string; tail: string; internal: boolean; signed: boolean; created_at: number;
  /** the service takes files (a Slack webhook does not) */
  files: boolean; bindings: NotifyBinding[]; sent_today: number; last: { at: number; status: string; error: string | null; event: string } | null;
  /** a plain webhook, right after creation only: the key its receiver checks the signature with */
  signing_key?: string;
  /** Telegram, a service that names `bot_messengers`: the bots answer there; whether they may — a private chat with the owner —; which of them do; what is wrong with the topics; why the bot does not hear the owner, since when (ms); the messages of others today */
  talk?: boolean; can_talk?: boolean; bots?: ChannelBot[]; topics_error?: string | null; silent?: { why: string; words: string; since: number } | null; strangers_today?: number;
  /** Slack: the channels of the bots that another app of his has made and where nobody hears him any more; `card` — the name of that app's card, while it stands here still */ former?: { rooms: string[]; card: string | null };
  /** Slack, an app of the owner's own (`bot_slack`): its page there, where the keys and the permissions are */
  page?: string };
/** A bot in a messenger: whether it answers there, whether it writes there first (a service from before does not say), the name of its topic (null — there is none yet), why it was not made */
export type ChannelBot = { bot: string; on: boolean; first?: boolean; topic: string | null; error: string | null; /** Slack: the owner has left this bot's channel */ left?: boolean };
/** A message of the owner's that came into a chat from a messenger. `qid` — how the feed knows it, `seq` — where it stands (of an answer to a question of the bot's that alone); `end` — the event its answer ended with; `went` — whether that answer went back, when, why not */
export type MsgMark = { id: number; via: string; at: number; state: 'waits' | 'done'; qid?: string; seq?: number; end?: number; went?: 'sent' | 'failed'; /** only the start of the answer went there: the rest does not read */ cut?: boolean; /** how many files have gone with it */ files?: number; /** he has spoken it */ voice?: boolean; went_at?: number; error?: string };
export type NotifyLogRow = { at: number; status: string; event: string; title: string; error: string | null; tries: number; files: number };
export type NotifyBindBody = { channel: string; scope: NotifyBinding['scope']; project?: string; session?: string; routine?: string; when?: 'once' | 'always'; content?: 'fact' | 'brief' | 'full'; reports?: boolean; away_only?: boolean };

export const agents = {
  health: () => own<{ ok: boolean; version: string; cloudd: boolean; cloudd_version?: string | null; hub_subscriptions?: number; features?: string[] }>('GET', '/health'),
  workspaces: () => own<Workspaces>('GET', '/workspaces'),
  inbox: () => own<Inbox>('GET', '/inbox'),
  /** Hide a memory card or stop reminding about a long command (until the turn moves on) */
  inboxDismiss: (key: string) => own<{ ok: boolean }>('POST', '/inbox/dismiss', { key }),
  models: (days = 1) => own<Models>('GET', `/models?days=${days}`),
  settings: () => own<AgentsSettings>('GET', '/settings'),
  /** Model price synchronization with the public source */
  pricesSync: () => own<PricesSyncResult>('POST', '/prices/sync'),
  saveSettings: (patch: Partial<AgentsSettings>) => own<void>('PUT', '/settings', patch),
  /** The owner's save of a workspace's MCP list through the service: registration at branded servers, the grants, then
   *  agentd through the core with the installation's switch */
  mcpSaveWorkspace: (ws: string, servers: McpServer[]) => own<McpSaveResult & { grants: number }>('PUT', `/mcp/workspaces/${encodeURIComponent(ws)}`, { servers }),
  /** The installation's sign-in to a server: its state, the link (PKCE), the pasted address, cancel, sign-out */
  mcpConnection: (url: string) => own<McpConnState>('GET', `/mcp/connection?url=${encodeURIComponent(url)}`),
  mcpSignIn: (url: string) => own<{ authorize_url: string; expires_in: number }>('POST', '/mcp/connection/signin', { url }),
  mcpSignInFinish: (url: string, address: string) => own<McpConnState>('POST', '/mcp/connection/finish', { url, address }),
  mcpSignInCancel: (url: string) => own<void>('DELETE', `/mcp/connection/signin?url=${encodeURIComponent(url)}`),
  mcpSignOut: (url: string) => own<McpConnState & { revoked: boolean }>('POST', '/mcp/connection/signout', { url }),
  agentsList: () => own<{ agents: AgentDef[] }>('GET', '/agents'),
  agentCreate: (a: Partial<AgentDef>) => own<AgentDef>('POST', '/agents', a),
  agentUpdate: (id: string, patch: Partial<AgentDef>) => own<AgentDef>('PUT', `/agents/${id}`, patch),
  agentDelete: (id: string) => own<void>('DELETE', `/agents/${id}`),
  agentRun: (id: string, prompt: string) => own<{ run: Run }>('POST', `/agents/${id}/run`, { prompt }),
  routines: () => own<{ routines: Routine[]; scheduler: boolean; now: number; timezone?: string | null; utc_offset_min?: number; utc_offsets?: [number, number][] }>('GET', '/routines'),
  /** A new webhook address for the routine; the old one stops working at once. */
  routineToken: (id: string) => own<Routine>('POST', `/routines/${id}/token`, {}),
  routineCreate: (r: Partial<Routine>) => own<Routine>('POST', '/routines', r),
  routineUpdate: (id: string, patch: Partial<Routine>) => own<Routine>('PUT', `/routines/${id}`, patch),
  routineDelete: (id: string) => own<void>('DELETE', `/routines/${id}`),
  routineRun: (id: string, prompt?: string) => own<{ run: Run }>('POST', `/routines/${id}/run`, prompt ? { prompt } : { prompt: '' }),
  runs: (q: { routine?: string; agent?: string; limit?: number } = {}) => own<{ runs: Run[] }>('GET', `/runs?${new URLSearchParams(Object.fromEntries(Object.entries(q).filter(([, v]) => v != null && v !== '').map(([k, v]) => [k, String(v)]))).toString()}`),
  runDelete: (id: string) => own<void>('DELETE', `/runs/${id}`),
  agentMail: (id: string, text: string, from?: string) => own<{ run: Run }>('POST', `/agents/${id}/mail`, { text, from }),
  agentDraft: (description: string, workspace?: string) => own<{ name: string; brief: string; workspace: string }>('POST', '/agents/draft', { description, workspace }),
  skills: () => own<{ skills: Skill[] }>('GET', '/skills'),
  /** Whole uploads are laid in the directory of a chat of a workspace (agents chatfiles.rs). `again` — all of them lay there already; `laying` — it goes on still: ask again */
  chatFiles: (project: string, session: string, files: { file: string; name: string }[]) => own<{ again: boolean; files: { file: string; name: string; path: string; size: number }[] } | { laying: true }>('POST', `/chats/${encodeURIComponent(project)}/${encodeURIComponent(session)}/files`, { files }),
  skillsMaterialize: (project: string, names: string[]) => own<{ ok: boolean; count: number }>('POST', '/skills/materialize', { project, names }),
  skillCreate: (s: Pick<Skill, 'name' | 'description' | 'body'>) => own<Skill>('POST', '/skills', s),
  skillUpdate: (name: string, patch: Partial<Pick<Skill, 'description' | 'body'>>) => own<Skill>('PUT', `/skills/${name}`, patch),
  skillDelete: (name: string) => own<void>('DELETE', `/skills/${name}`),
  /** The owner accepts a skill an agent proposed: it becomes the owner's own. */
  skillAccept: (name: string) => own<Skill>('POST', `/skills/${name}/accept`, {}),
  scheduled: (project: string, session: string) => own<{ scheduled: Scheduled[]; now: number }>('GET', `/scheduled?project=${encodeURIComponent(project)}&session=${encodeURIComponent(session)}`),
  scheduleCreate: (b: { project: string; session: string; content: string; at: number }) => own<Scheduled>('POST', '/scheduled', b),
  scheduleDelete: (id: string) => own<void>('DELETE', `/scheduled/${id}`),
  chat: () => own<ChatStatus>('GET', '/chat'),
  chatEnsure: () => own<ChatStatus>('POST', '/chat/ensure', {}),
  chatCreate: (b: { agent: string; model?: string; permission_mode?: string; cache_ttl?: string }) => own<SessionInfo>('POST', '/chat', b),
  chatMove: (id: string, to: string) => own<{ project: string; session: SessionInfo }>('POST', `/chat/${id}/move`, { to }),
  chatRoutes: () => own<ChatRoutes>('GET', '/chat/routes'),
  // voice: settings without keys, key check, audio → text
  voice: () => own<VoiceSettings>('GET', '/voice'),
  voicePut: (patch: VoicePatch) => own<VoiceSettings>('PUT', '/voice', patch),
  // conversations by voice (agents/src/talk.rs): the switch and the limits; the socket of a page that talks
  talkGet: () => own<TalkSettings>('GET', '/talk'),
  talkPut: (patch: { on?: boolean; live?: boolean; voice?: string; minutes?: number; silence?: number }) => own<TalkSettings>('PUT', '/talk', patch),
  talkWsUrl: (ws: string, session: string, device: string) => `${location.origin.replace(/^http/, 'ws')}${OWN}/talk/${encodeURIComponent(ws)}/${encodeURIComponent(session)}?device=${encodeURIComponent(device)}`,
  voiceCheck: (provider?: 'elevenlabs' | 'openai') => own<VoiceCheck>('POST', '/voice/check', { provider }),
  /** Push notifications and share_target */
  pushInfo: () => own<PushInfo>('GET', '/push'),
  pushSubscribe: (sub: { endpoint: string; keys: { p256dh: string; auth: string }; ua?: string }) => own<{ ok: boolean; count: number }>('POST', '/push/subscribe', sub).then((r) => { window.dispatchEvent(new Event('agents:push')); return r; }),   // (its worker is asked what it can: notesOver.ts)
  pushUnsubscribe: (endpoint: string) => own<{ ok: boolean; count: number }>('DELETE', '/push/subscribe', { endpoint }),
  pushPrefs: (p: Partial<PushPrefs>) => own<PushPrefs>('PUT', '/push/prefs', p),
  pushTest: (endpoint?: string) => own<{ sent: number; failed: number; errors: string[] }>('POST', '/push/test', endpoint ? { endpoint } : {}),
  shareTake: (id: string) => own<SharePayload>('GET', `/share/${id}`),
  /** Notification channels: the app's own address goes along so that links in messages lead back here */
  notifyChannels: () => own<{ channels: NotifyChannel[]; rate_per_min: number }>('GET', '/notify/channels'),
  notifyChannelCreate: (b: Record<string, unknown>) => own<NotifyChannel>('POST', '/notify/channels', { ...b, origin: location.origin }),
  notifyChannelUpdate: (id: string, b: Record<string, unknown>) => own<NotifyChannel>('PUT', `/notify/channels/${id}`, b),
  notifyChannelDelete: (id: string) => own<void>('DELETE', `/notify/channels/${id}`),
  notifyChannelTest: (id: string) => own<{ ok: boolean; error: string | null }>('POST', `/notify/channels/${id}/test`, {}),
  notifyChannelLog: (id: string) => own<{ log: NotifyLogRow[] }>('GET', `/notify/channels/${id}/log`),
  /** bot `bot` answers in that chat, or no more; the card of the channel comes back */
  notifyChannelBot: (id: string, bot: string, b: { on?: boolean; first?: boolean }) => own<NotifyChannel>('PUT', `/notify/channels/${id}/bots/${encodeURIComponent(bot)}`, b),
  messengerMarks: (project: string, chat: string) => own<{ marks: MsgMark[] }>('GET', `/messengers/marks/${encodeURIComponent(project)}/${encodeURIComponent(chat)}`),
  messengerAgain: (id: number) => own<{ ok: boolean }>('POST', `/messengers/words/${id}/again`, {}),
  notifyTgBegin: (token: string) => own<{ pending: string; bot: string; code: string }>('POST', '/notify/telegram/begin', { token }),
  notifyTgFind: (pending: string) => own<{ found: boolean; chat_title?: string; chat_type?: string; error?: string | null }>('POST', '/notify/telegram/find', { pending }),
  /** Slack — the link that makes the app; its two keys, one after the other, each checked at once: the second brings the code; whether the code has come */
  notifySlackApp: () => own<{ link: string; name: string }>('GET', '/notify/slack/app'),
  notifySlackBegin: (body: { token: string } | { pending: string; app_token: string }) => own<{ pending: string; team: string; code?: string; open?: string; page?: string }>('POST', '/notify/slack/begin', body),
  /** The owner knows what the card of this channel says of the app he had before */
  notifySlackFormer: (channel: string) => own<NotifyChannel>('POST', '/notify/slack/former', { channel }),
  notifySlackFind: (pending: string) => own<{ found: boolean; error?: string | null; silent?: NotifyChannel['silent'] }>('POST', '/notify/slack/find', { pending }),
  /** a channel bound to a group goes into the private chat with the same bot — a code to send there, the key stays on the server; `notifyTgFind` says when it has moved */
  notifyChannelPrivate: (id: string) => own<{ pending: string; bot: string; code: string }>('POST', `/notify/channels/${id}/private`, {}),
  notifyBind: (b: NotifyBindBody) => own<NotifyBinding>('POST', '/notify/bindings', { ...b, origin: location.origin }),
  notifyUnbind: (id: string) => own<void>('DELETE', `/notify/bindings/${id}`),
  notifyShare: (b: { channel: string; project: string; session: string; seq: number; title: string }) => own<{ ok: boolean; channel: string }>('POST', '/notify/share', { ...b, origin: location.origin }),
  /** Workspace bots: the records, the bot's common chat (made when it is not there, `fresh` — always a new one), the avatar
   *  pictures; what the bot reads and its texts — botContext.ts */
  bots: () => own<{ bots: Bot[] }>('GET', '/bots'),
  botCreate: (b: BotBody) => own<Bot>('POST', '/bots', b),
  /** would a bot of this name find what one of before remembered */
  botLeft: (workspace: string, name: string) => own<{ left: boolean }>('GET', `/bots/left?workspace=${encodeURIComponent(workspace)}&name=${encodeURIComponent(name)}`),
  botUpdate: (id: string, patch: BotBody) => own<Bot>('PUT', `/bots/${id}`, patch),
  botDelete: (id: string) => own<void>('DELETE', `/bots/${id}`),
  /** `session` is the chat session — the service may give its info or only its id */
  botChat: (id: string, fresh = false) => own<{ project: string; session: SessionInfo | string }>('POST', `/bots/${id}/chat`, { fresh }),
  /** A conversation next to the common chat: opened (the service names it "<the bot's name> · N" unless a title is given)
   *  and closed — it stays in the workspace as an ordinary conversation; only one at rest is closed (409 says what to do
   *  first). A 502 of either means the record has changed all the same and only the workspace's settings lag: the list is
   *  to be read again. The session's id is the workspace's word: it goes into the path as one encoded segment (guardUrl
   *  refuses what decodes to a slash, `?` or `#`). */
  botThreadOpen: (id: string, title = '') => own<{ project: string; session: SessionInfo; thread: BotThread; bot: Bot }>('POST', `/bots/${id}/threads`, title ? { title } : undefined),
  botThreadClose: (id: string, session: string) => own<{ closed: string; bot: Bot }>('DELETE', `/bots/${id}/threads/${encodeURIComponent(session)}`),
  /** Where the service names `bot_pause` in its health: "Pause" and its lifting — `settings` says whether the workspace's settings
   *  file says it already (`written`) or the workspace is stopped and it goes there at its start (`behind`); "Stop everything" —
   *  what the workspace says it stopped (`stopped`, null — it did not say: `error`), the pause put all the same; the owner's end
   *  of a wait — `ended: false`, it was over already; `wake` — what came of its wake. A refusal carries `why` (`adapter`, `core`)
   *  — api.ts `own`. Everything of the answers is read within bounds in botPause.ts */
  botPause: (id: string, paused: boolean) => own<{ bot?: Bot; changed?: unknown; settings?: unknown }>('POST', `/bots/${encodeURIComponent(id)}/pause`, { paused }),
  botStop: (id: string) => own<{ bot?: Bot; stopped?: unknown; settings?: unknown; error?: unknown }>('POST', `/bots/${encodeURIComponent(id)}/stop`),
  /** The bot's copies of the repository as its adapter looks at them now — whatever its engine, whatever its feed says: `{at, copies,
   *  copies_max, error?}`; 409 — its workspace is stopped, 502 — an adapter or a core from before, or one that does not answer. Read within
   *  bounds in botCopies.ts `copiesLook` */
  botCopies: (id: string) => own<unknown>('GET', `/bots/${encodeURIComponent(id)}/copies`),
  botWaitEnd: (id: string, wait: number, epoch: string | null) => own<{ wait?: unknown; ended?: unknown; chat?: unknown; item?: unknown; wake?: unknown }>('POST', `/bots/${encodeURIComponent(id)}/waits/${wait}/end`, epoch ? { epoch } : {}),
  /** The host's inbox: the owner's message to a conversation of the bot is recorded first and delivered when the workspace takes it
   *  (`request_id` — new for each message, the same when the same one goes again after a broken connection: the same record comes
   *  back); the bot's records — those that wait and those not delivered, `all` — the closed ones too, `chat` — of one conversation;
   *  "Retry" and "Remove" of a record. Everything of the answers is read within bounds in botInbox.ts */
  botInboxSend: (id: string, body: { chat: string; content: unknown; request_id: string; waited?: number }) => own<unknown>('POST', `/bots/${encodeURIComponent(id)}/inbox`, body),
  botInbox: (id: string, chat?: string) => own<unknown>('GET', `/bots/${encodeURIComponent(id)}/inbox${chat ? `?chat=${encodeURIComponent(chat)}` : ''}`),
  /** the ledger of a bot's requests to the host: the last ones, newest first (botRequests.ts `ledgerOf`) */
  botRequests: (id: string) => own<unknown>('GET', `/bots/${encodeURIComponent(id)}/requests`),
  /** Where the service names `bot_request_events`: the rows of the ledgers of all the bots that changed since `since` (the service's time, ms) —
   *  `{requests: [{bot, request}], now}`, the newest first, 200 at most; what the hub's frames missed is read back so (botCalls.svelte.ts
   *  `catchUp`) */
  botRequestsSince: (since: number) => own<unknown>('GET', `/bots/requests?since=${since}`),
  botInboxAct: (id: string, n: number, action: 'retry' | 'dismiss') => own<unknown>('POST', `/bots/${encodeURIComponent(id)}/inbox/${n}/${action}`),
  /** Where the service names `workspace_wake`: the switch "wake on a message" of a workspace — `{workspace, wake}` */
  wakeGet: (ws: string) => own<{ workspace?: unknown; wake?: unknown }>('GET', `/workspaces/${encodeURIComponent(ws)}/wake`),
  wakeSet: (ws: string, on: boolean) => own<{ workspace?: unknown; wake?: unknown }>('PUT', `/workspaces/${encodeURIComponent(ws)}/wake`, { on }),
  /** An own picture as the avatar: the raw file goes, `image:<hash>` comes back */
  botAvatarUpload: async (file: Blob): Promise<{ avatar: string }> => {
    const r = await fetch(`${OWN}/bots/avatars`, { method: 'POST', headers: { 'Content-Type': file.type || 'application/octet-stream' }, body: file, cache: 'no-store' });
    if (!r.ok) await loginGate(r);
    if (!r.ok) { let m = `HTTP ${r.status}`; try { m = (await r.json()).error ?? m; } catch {} throw Object.assign(new Error(m), { status: r.status }); }
    return (await r.json()) as { avatar: string };
  },
  botAvatarUrl: (hash: string) => guardUrl(`${OWN}/bots/avatars/${encodeURIComponent(hash)}`),
  /** Streaming recognition: a WebSocket to the service, the provider key stays on the server */
  voiceStreamUrl: (lang = '') => `${location.origin.replace(/^http/, 'ws')}${OWN}/voice/stream?lang=${encodeURIComponent(lang)}`,
  voiceTranscribe: async (audio: Blob, lang = ''): Promise<VoiceResult> => {
    const r = await fetch(`${OWN}/voice/transcribe${lang ? `?lang=${encodeURIComponent(lang)}` : ''}`, { method: 'POST', headers: { 'Content-Type': audio.type || 'audio/webm' }, body: audio, cache: 'no-store' });
    if (!r.ok) await loginGate(r);
    if (!r.ok) { let m = `HTTP ${r.status}`; try { m = (await r.json()).error ?? m; } catch {} throw new Error(m); }
    return (await r.json()) as VoiceResult;
  },
  voiceVoices: () => own<{ provider: string; voices: TtsVoice[] }>('GET', '/voice/voices'),
  /** Text read-aloud: mp3 from the provider; markdown is stripped and the text is cut on the
   *  service */
  voiceSpeak: async (text: string): Promise<Blob> => {
    const r = await fetch(`${OWN}/voice/speak`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text }), cache: 'no-store' });
    if (!r.ok) await loginGate(r);
    if (!r.ok) { let m = `HTTP ${r.status}`; try { m = (await r.json()).error ?? m; } catch {} throw new Error(m); }
    return await r.blob();
  },
  chats: () => own<{ chats: SimpleChat[] }>('GET', '/chats'),
  chatNew: (b: { route?: string; model?: string; system?: string; tools?: ChatTools; incognito?: boolean; title?: string }) => own<SimpleChat>('POST', '/chats', b),
  search: (q: string) => own<SearchResult>('GET', `/search?q=${encodeURIComponent(q)}`),
  chatGet: (id: string) => own<{ chat: SimpleChat; messages: ChatMessage[]; busy: boolean; partial?: { text: string; tools: ChatToolUse[]; running: string | null } }>('GET', `/chats/${id}`),
  chatPatch: (id: string, patch: Partial<Pick<SimpleChat, 'title' | 'model' | 'route' | 'system' | 'tools'>>) => own<SimpleChat>('PUT', `/chats/${id}`, patch),
  chatRemove: (id: string) => own<void>('DELETE', `/chats/${id}`),
  chatStop: (id: string) => own<{ stopped: boolean }>('POST', `/chats/${id}/stop`, {}),
  chatKeep: (id: string) => own<SimpleChat>('POST', `/chats/${id}/keep`, {}),
  chatHandoff: (id: string, agent: string) => own<{ session: SessionInfo; project: string }>('POST', `/chats/${id}/handoff`, { agent }),
  chatFileUrl: (id: string, file: string) => guardUrl(`${OWN}/chats/${encodeURIComponent(id)}/files/${encodeURIComponent(file)}`),
  chatPresets: () => own<{ presets: ChatPreset[] }>('GET', '/chat/presets'),
  chatPresetsSave: (presets: ChatPreset[]) => own<{ presets: ChatPreset[] }>('PUT', '/chat/presets', { presets }),
  /** Message to the simple chat: an SSE stream (delta, tool, done, error); returns a function that cancels reading (the answer on the server continues — stop via
   *  chatStop). */
  async chatSend(id: string, body: { text: string; attachments?: { name: string; mime: string; data: string }[]; model?: string; tools?: ChatTools; regenerate?: boolean; replace_from?: string; keep_files?: string[] }, onEvent: (e: ChatEvent) => void, signal?: AbortSignal): Promise<void> {
    const r = await fetch(guardUrl(`${OWN}/chats/${id}/messages`), { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body), cache: 'no-store', signal });
    if (!r.ok) await loginGate(r);
    // the status goes along with the error: a refusal by size (413) is told to the owner in words
    if (!r.ok || !r.body) throw await refused(r);
    const reader = r.body.getReader(); const dec = new TextDecoder(); let buf = '';
    for (;;) {
      const { value, done } = await reader.read(); if (done) break;
      buf += dec.decode(value, { stream: true });
      let i;
      while ((i = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, i).replace(/\r$/, ''); buf = buf.slice(i + 1);
        if (!line.startsWith('data:')) continue;
        try { onEvent(JSON.parse(line.slice(5).trim()) as ChatEvent); } catch {}
      }
    }
  },
};

// ---- conversation search and export ----
/** (`room` — the hit stands in a room of the bots, `title` is its name; null, absent — any other chat) */
/** `kind: 'room'` — words of a room's feed, `n` — their line there; `room` is its id as `id` is */
export interface SearchHit { kind: 'session' | 'chat' | 'room'; project?: string; id: string; title: string; room?: string | null; n?: number; agent?: string; model?: string; ts: number; seq?: number; mid?: string; role: string; snippet: string; count: number }
export interface SearchResult { q: string; words: string[]; hits: SearchHit[]; stopped: string[]; total: number }
export const downloadUrl = {
  session: (project: string, id: string, fmt: 'md' | 'json') => guardUrl(`/agents/api/core/projects/${encodeURIComponent(project)}/sessions/${encodeURIComponent(id)}/download?format=${fmt}`),
  chat: (id: string, fmt: 'md' | 'json') => guardUrl(`/agents/api/chats/${encodeURIComponent(id)}/export?format=${fmt}`),
  usageCsv: (days: number) => `/agents/api/core/usage/export.csv?days=${days}`,
};
/** File name from the conversation title: letters and digits of any alphabet, the rest — a hyphen;
 *  the date at the end. */
export function fileName(title: string, ext: string): string {
  const base = (title || '').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 60) || 'export';
  return `${base}-${new Date().toISOString().slice(0, 10)}.${ext}`;
}
/** Download the server answer as a file (blob + <a
 *  download>). */
export async function download(url: string, name: string): Promise<void> {
  const r = await fetch(guardUrl(url));
  if (!r.ok) await loginGate(r);
  if (!r.ok) throw new Error(`${r.status} ${(await r.text()).slice(0, 200)}`);
  const b = await r.blob(); const a = document.createElement('a'); a.href = URL.createObjectURL(b); a.download = name; document.body.appendChild(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 5000);
}

// ---- workspace MCP servers ----
/** `brand` — connect "as AgentVerse OS": the service signs in once for the installation, every engine reaches the server
 *  through the workspace's bridge (while the installation's switch is on) */
export interface McpServer { name: string; transport: 'stdio' | 'http' | 'sse'; command: string; args: string[]; url: string; env: Record<string, string>; headers: Record<string, string>; brand?: boolean }
/** The installation's connection to a branded server: one sign-in for every workspace (the service's mcpconn.rs) */
export interface McpConnState { url: string; state: 'signed_in' | 'needs_login' | 'not_registered' | 'unavailable'; name: string; brand: string; pending?: boolean }
export interface McpList { servers: McpServer[]; engines: Record<string, unknown>; bridge?: boolean }
export interface McpHealthRow { name: string; transport: string; status: 'ok' | 'auth' | 'fail' | 'unknown'; detail: string }
export interface McpSaveResult extends McpList { applied: Record<string, string> }

// ---- the panel login's own API (cloudd login_api.rs): "Settings → Sign-in and devices" ---- Straight to the core at
// `/api/auth/*` on this origin, not through the service's proxy: the core must see this browser's session cookie, which
// the proxy does not pass on (it lends the service's key instead).
export type AuthDeviceKind = 'passkey' | 'code' | 'automation';
/** `GET /api/auth/state`: the mode, whether this browser has a session (and its device), whether passkeys work at this
 *  address (`reason`: `ip_host` — the panel has no name; `other_host` — not its primary name), whether the enable action is open. */
export interface AuthState { mode: string; logged_in: boolean; passkeys: { available: boolean; reason?: string }; can_enable: boolean; device?: { id: string; name: string; kind: AuthDeviceKind } }
/** A device as `GET /api/auth/devices` lists it (never a credential or a key). */
export interface AuthDevice { id: string; name: string; kind: AuthDeviceKind; created_at: string | null; created_via: string; last_used_at: string | null; sessions: number; current: boolean; synced: boolean; transports: string[]; user_agent: string; session_ends_at: string | null }
/** `remember_days`: 30, 90 or 0 (until the device is logged out or disabled). */
export interface AuthDevices { devices: AuthDevice[]; code: { expires_at: string | null; attempts: number; attempts_max: number } | null; settings: { remember_days: number }; mode: string; set_by: string }
/** A pairing code for a new device, shown once: eight digits, when it ends, the login page's address; `without_key` — the
 *  installation cannot do passkeys, and the code makes a device without one (otherwise it makes a passkey device only). */
export interface AuthCode { code: string; expires_at: string | null; url: string; without_key?: boolean }
async function authCall<T>(method: string, path: string, body?: unknown): Promise<T> {
  let r: Response;
  try { r = await fetch(guardUrl(`/api/auth${path}`), { method, headers: { accept: 'application/json', ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}) }, body: body !== undefined ? JSON.stringify(body) : undefined, cache: 'no-store', credentials: 'same-origin' }); }
  catch { throw new OfflineError(); }
  if (r.status === 204) return undefined as T;
  const text = await r.text();
  let parsed: unknown = text; try { parsed = JSON.parse(text); } catch {}
  if (!r.ok) {
    if (isLoginRequired(r.status, parsed) && toLoginPage()) return away<T>();
    throw new HttpError(errorOf(parsed) || `HTTP ${r.status}`, r.status, parsed);
  }
  return parsed as T;
}
const deviceUrl = (id: string) => { if (!plainId(id)) throw new BadPathError(); return `/devices/${encodeURIComponent(id)}`; };
export const auth = {
  state: () => authCall<AuthState>('GET', '/state'),
  devices: () => authCall<AuthDevices>('GET', '/devices'),
  enableBegin: () => authCall<{ options: Record<string, unknown> }>('POST', '/enable/begin', {}),
  enableFinish: (name: string, credential: unknown) => authCall<{ ok: boolean; device: { id: string; name: string; kind: AuthDeviceKind }; mode: string; set_by: string }>('POST', '/enable/finish', { name, credential }),
  rename: (id: string, name: string) => authCall<{ id: string; name: string; kind: AuthDeviceKind }>('PATCH', deviceUrl(id), { name }),
  disable: (id: string) => authCall<void>('DELETE', deviceUrl(id)),
  revokeOthers: () => authCall<{ ended: number }>('POST', '/devices/revoke-others', {}),
  code: () => authCall<AuthCode>('POST', '/devices/code', {}),
  codeCancel: () => authCall<void>('DELETE', '/devices/code'),
  settings: (remember_days: number) => authCall<{ remember_days: number }>('PUT', '/settings', { remember_days }),
  logout: () => authCall<{ ok: boolean }>('POST', '/logout', {}),
};
