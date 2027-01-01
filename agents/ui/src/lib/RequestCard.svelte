<!-- A request of an agent that waits for the owner — leave for a tool, a plan, a question of the engine — with the buttons that answer it: a card of "Inbox"
     (sections/Inbox.svelte) and of the room whose bot asks (rooms/RoomFeed.svelte). `head` — what stands over it: whose it is; `told`
     — it says what is asked too ("Sova asks"). It draws nothing once it was answered. Its styles are those of `.inbox .item` in app.css. -->
<script module lang="ts">
  // What the owner has begun with a request — picked, typed, sent, refused — is kept by the request, not by its card: a card goes and comes back (the filter of a
  // workspace, a frame of "Inbox" put together before the answer), and what he typed is there, and an answered one is not. Two chats may have requests of one
  // number, and one chat too — an engine started again counts from the beginning: the place of the request in the chat's journal tells those apart (`seq`)
  const picks = $state<Record<string, Record<string, string[]>>>({});
  const custom = $state<Record<string, Record<string, string>>>({});
  const pending = $state<Record<string, boolean>>({});
  const errors = $state<Record<string, string>>({});
  const resolved = $state<Record<string, boolean>>({});
  /** "Inbox" are left: what was begun there and not sent is let go, as it always was */
  export function leaveRequests() { for (const m of [picks, custom, errors]) for (const k of Object.keys(m)) delete m[k]; }
</script>

<script lang="ts">
  import type { Snippet } from 'svelte';
  import { data, msg } from './state.svelte';
  import { api, type InboxItem, type PendingReq } from './api';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import PlanText from './PlanText.svelte';
  import { changeOf, isQuestion, partly, planOf, pendingSummary as summary } from './pending';
  let { it, p, head, told = false }: { it: InboxItem; p: PendingReq; head?: Snippet; told?: boolean } = $props();
  const key = $derived(`${it.project}:${it.session.id}:${p.request_id}:${p.seq}`);
  const canAnswer = $derived((p.input?.questions ?? []).length > 0 && (p.input.questions as any[]).every(q => custom[key]?.[q.question]?.trim() || picks[key]?.[q.question]?.length));
  async function decide(body: { behavior: 'allow' | 'deny'; [key: string]: unknown }) {
    const k = key; if (pending[k] || resolved[k]) return;
    pending[k] = true; errors[k] = '';
    try { await api.sessionPermission(it.project, it.session.id, { request_id: p.request_id, ...body }); resolved[k] = true; await Promise.all([data.loadInbox(), data.loadWs()]); }
    catch (e) { errors[k] = msg(e); }
    finally { pending[k] = false; }
  }
  // (what a request is about: pending.ts — one place for the card and the list of bots)
  function pick(q: string, label: string, multi: boolean) {
    const cur = picks[key]?.[q] ?? []; const next = multi ? (cur.includes(label) ? cur.filter(l => l !== label) : [...cur, label]) : [label];
    picks[key] = { ...(picks[key] ?? {}), [q]: next };
  }
  function answer() {
    if (!canAnswer) { errors[key] = t('ux.answerRequired'); return; }
    const answers: Record<string, string> = {};
    for (const q of p.input?.questions ?? []) { const own = custom[key]?.[q.question]?.trim(); answers[q.question] = own || (picks[key]?.[q.question] ?? []).join(', '); }
    decide({ behavior: 'allow', answers });
  }
  const what = $derived(changeOf(p) || summary(p));
  /** "Allow always" — where the engine takes such an answer (the card of the chat asks the same) */
  const always = $derived(p.kind !== 'acp' || !p.options || p.options.some(o => o.kind === 'allow_always'));
  /** Claude Code rule suggestion on a permission request (permission_suggestions). */
  const rule = $derived(((p.suggestions ?? []) as any[]).flatMap(s => (s?.rules ?? []) as any[]).map(r => (r.ruleContent ? `${r.toolName}(${r.ruleContent})` : r.toolName)).filter(Boolean).join(', '));
</script>

{#if !resolved[key]}
<div class="item card-s" data-request={p.request_id} aria-busy={pending[key]}>
  {@render head?.()}
  {#if isQuestion(p)}
    {#if !told}<div class="what"><Icon name="inbox" size="s" /> {t('inbox.asks')}</div>{/if}
    {#each p.input?.questions ?? [] as q (q.question)}
      <div class="what" style="font-size: 13.5px"><b>{q.header ? q.header + ': ' : ''}</b>{q.question}</div>
      <div class="opts">{#each q.options ?? [] as o (o.label)}<button class="sm" class:active={(picks[key]?.[q.question] ?? []).includes(o.label)} aria-pressed={(picks[key]?.[q.question] ?? []).includes(o.label)} disabled={pending[key]} title={o.description} onclick={() => pick(q.question, o.label, !!q.multiSelect)}>{o.label}</button>{/each}<input class="sm" disabled={pending[key]} aria-label={t('ux.answerField', { question: q.question })} placeholder={t('inbox.own')} style="flex: 1; min-width: 160px" value={custom[key]?.[q.question] ?? ''} oninput={(e) => { custom[key] = { ...(custom[key] ?? {}), [q.question]: (e.target as HTMLInputElement).value }; }} /></div>
    {/each}
    <div class="acts"><button class="primary" disabled={pending[key] || !canAnswer} onclick={answer}>{t('inbox.answer')}</button><button class="ghost" disabled={pending[key]} onclick={() => decide({ behavior: 'deny', message: t('inbox.declined') })}>{t('agents.skip')}</button></div>
  {:else}
    {#if planOf(p)}{#if !told}<div class="what"><Icon name="shield" size="s" /><b>{t('plan.title')}</b></div>{/if}<PlanText text={planOf(p)} />{:else}<div class="what"><Icon name="shield" size="s" /><b>{p.tool_name}</b>{#if what}<code class="block">{what}</code>{/if}</div>{#if p.title || p.reason}<div class="muted sm">{[p.title, p.reason].filter(Boolean).join('. ')}</div>{/if}{#if partly(p)}<div class="muted sm" data-partly>{t('inbox.partly')}</div>{/if}{/if}{#if rule}<div class="muted sm">{t('perm.rule')}: <code>{rule}</code></div>{/if}
    <div class="acts"><button class="primary" disabled={pending[key]} onclick={() => decide({ behavior: 'allow' })}>{t('agents.allow')}</button>{#if always}<button disabled={pending[key]} onclick={() => decide({ behavior: 'allow', remember: true, scope: 'project' })}>{rule ? t('perm.remember') + ' · ' + t('perm.scopeProjectShort') : t('agents.allowAlways')}</button>{/if}<button class="ghost danger" disabled={pending[key]} onclick={() => decide({ behavior: 'deny' })}>{t('agents.deny')}</button></div>
  {/if}
  {#if errors[key]}<div class="err" role="alert">{errors[key]}</div>{/if}
</div>
{/if}
