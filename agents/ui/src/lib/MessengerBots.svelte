<!-- Who answers in a messenger: the bots with their faces, a switch each — in the form of a new channel and in the card of one that is there. The whole row is the
     switch: a finger does not have to hit 36 px. Under a name: his topic there — in Slack his channel —, what does not go with it, and, where two workspaces have
     bots, his own. -->
<script lang="ts">
  import { data } from './state.svelte';
  import { t } from './i18n';
  import BotAvatar from './BotAvatar.svelte';
  import { placeWords } from './messengers.svelte';
  import type { ChannelBot } from './api';
  let { on, there = [], busy = '', disabled = false, kind = 'telegram', onflip }: { on: (bot: string) => boolean; /** the kind of the channel */ kind?: string; /** what the channel says of each */ there?: ChannelBot[]; /** the bot whose switch is on its way */ busy?: string; disabled?: boolean; onflip: (bot: string, to: boolean) => void } = $props();
  const places = $derived(new Set(data.bots.map((b) => b.workspace)).size);
  const of = (id: string) => there.find((x) => x.bot === id);
</script>

{#if data.bots.length}
  <div class="mb" data-messenger-bots>
    {#each data.bots as b (b.id)}{@const x = of(b.id)}{@const is = on(b.id)}
      <button type="button" class="mb-row" role="switch" aria-checked={is} aria-label={t(kind === 'slack_app' ? 'msgr.sl.switch' : 'msgr.switch', { name: b.name })} aria-busy={busy === b.id || undefined} {disabled} data-bot={b.id} onclick={() => onflip(b.id, !is)}>
        <BotAvatar avatar={b.avatar} size={26} />
        <span class="mb-n"><b>{b.name}</b>{#if is && x}{@const p = placeWords(kind, x)}<small class:bad={p.bad}>{p.text}</small>{:else if places > 1}<small>{b.workspace}</small>{/if}</span>
        <span class="switch" class:on={is} aria-hidden="true"></span>
      </button>
    {/each}
  </div>
{:else if data.botsLoaded}<p class="muted sm">{t('msgr.noBots')}</p>{/if}

<style>
  .mb { display: grid; min-width: 0; }
  .mb-row { display: flex; align-items: center; gap: 10px; width: 100%; height: auto; min-height: 44px; padding: 5px 2px; border: 0; border-top: 1px solid var(--line-1); border-radius: 0; background: transparent; color: var(--fg-1); text-align: start; white-space: normal; }
  .mb-row:first-child { border-top: 0; }
  .mb-row[aria-busy="true"] { opacity: .6; }
  .mb-n { flex: 1; display: grid; gap: 1px; min-width: 0; font-size: 13px; line-height: 1.35; overflow-wrap: anywhere; }
  .mb-n b { font-weight: 600; }
  .mb-n small { font-size: 12px; font-weight: 400; color: var(--fg-3); }
  .mb-n small.bad { color: var(--bad); }
  .mb-row .switch { pointer-events: none; }
</style>
