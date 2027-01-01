<!-- The web address a workflow is started by: the service makes it with the first start of that kind, and keeps it. A request to it — from a device of the owner's,
     from another program — starts a run, its body goes to the first steps as data. Whoever knows the address can start it; with a key only a request with the
     signature of its body does. The words of the signing are those of a routine's webhook (i18n messages/jobs.ts). -->
<script lang="ts">
  import { tick } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { toast } from '../toast.svelte';
  import type { OpenFlow } from './open.svelte';
  let { f, onclose }: { f: OpenFlow; onclose?: () => void } = $props();
  const hook = $derived(f.row?.hook ?? null), url = $derived(hook ? `${location.origin}/agents/api/hooks/${hook.token}` : ''), locked = $derived(!!f.locked);
  let busy = $state(''), said = $state(''), key = $state(''), copied = $state('');
  let keyEl = $state<HTMLElement | null>(null), box = $state<HTMLElement | null>(null), copyT: ReturnType<typeof setTimeout> | undefined;
  async function act(what: string, ask: string, run: () => Promise<void>) { if (busy || (ask && !window.confirm(ask))) return; busy = what; said = ''; try { await run(); } catch (e) { said = f.words(e); } finally { busy = ''; }
    // (the button that was pressed is another one now, and has let the focus go: the keys go on working here)
    await tick(); if (!document.activeElement || document.activeElement === document.body) box?.focus({ preventScroll: true }); }
  const anew = () => act('new', t('fl.hk.newAsk'), async () => { await f.newHook(); toast(t('fl.hk.newDone'), 'info'); });
  const sign = (again: boolean) => act('sign', again ? t('bj.sig.renewConfirm') : '', async () => { key = await f.signHook(); });
  const free = () => act('free', t('fl.hk.offAsk'), async () => { await f.freeHook(); key = ''; });
  async function copy(what: 'url' | 'key') {
    try { await navigator.clipboard.writeText(what === 'url' ? url : key); copied = what; clearTimeout(copyT); copyT = setTimeout(() => { copied = ''; }, 2000); }
    catch { const e = what === 'key' ? keyEl : document.querySelector<HTMLElement>('[data-hook-url]'); if (e) getSelection()?.selectAllChildren(e); }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="fl-hook" class:fl-tight={!!onclose} data-hook tabindex="-1" bind:this={box} onkeydown={(e) => { if (e.key === 'Escape' && onclose) { e.preventDefault(); e.stopPropagation(); onclose(); } }}>
  {#if !hook}<p class="hint" role="status">{t('fl.hk.wait')}</p>
  {:else}
    <code class="fl-url" data-hook-url>{url}</code>
    <div class="fl-hk-row"><button type="button" class="sm" data-hook-copy onclick={() => void copy('url')}><Icon name={copied === 'url' ? 'check' : 'copy'} size="s" />{t(copied === 'url' ? 'md.copied' : 'md.copy')}</button>
      {#if !locked}<button type="button" class="sm ghost" data-hook-new disabled={!!busy} onclick={() => void anew()}>{t('fl.hk.new')}</button>{/if}</div>
    <p class="hint">{t('fl.hk.how')}</p>
    <p class="hint" class:ok={hook.signed} data-hook-signed={hook.signed ? 'yes' : 'no'}>{t(hook.signed ? 'fl.hk.signed' : 'fl.hk.unsigned')}</p>
    {#if !locked}<div class="fl-hk-row">{#if hook.signed}<button type="button" class="sm ghost" data-hook-renew disabled={!!busy} onclick={() => void sign(true)}>{t('bj.sig.renew')}</button><button type="button" class="sm ghost" data-hook-free disabled={!!busy} onclick={() => void free()}>{t('bj.sig.off')}</button>
      {:else}<button type="button" class="sm" data-hook-sign disabled={!!busy} onclick={() => void sign(false)}>{t('bj.sig.on')}</button>{/if}</div>{/if}
    {#if key}<div class="fl-key" role="status" data-hook-key><p class="hint">{t('bj.sig.key')}</p><code bind:this={keyEl}>{key}</code><button type="button" class="sm" data-hook-key-copy onclick={() => void copy('key')}><Icon name={copied === 'key' ? 'check' : 'copy'} size="s" />{t(copied === 'key' ? 'md.copied' : 'bj.sig.copy')}</button>
      <p class="hint">{t('bj.sig.how', { header: 'X-AgentVerse-Signature: sha256=<hex>' })} <code>printf %s "$BODY" | openssl dgst -sha256 -hmac "$KEY"</code></p></div>{/if}
    {#if said}<p class="hint bad" role="alert">{said}</p>{/if}
  {/if}
</div>

<style>
  .fl-hook:focus { outline: none; } .fl-hook { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; min-width: 0; } .fl-hook.fl-tight { padding: 10px; }
  .fl-hook .hint { margin: 0; font-size: 12px; line-height: 16px; color: var(--fg-3); overflow-wrap: anywhere; } .hint.ok { color: var(--ok-text); } .hint.bad { color: var(--bad-text); }
  code { font-family: var(--mono); font-size: 12px; line-height: 17px; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; } .fl-url, .fl-key > code { padding: 8px 10px; background: var(--bg-4); border: 1px solid var(--line-1); border-radius: var(--r-1); }
  .fl-hk-row { display: flex; flex-wrap: wrap; gap: 8px; } .fl-key { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; } .fl-key > button { justify-self: start; }
  @media (pointer: coarse) { .fl-hook button { min-height: 44px; } }
</style>
