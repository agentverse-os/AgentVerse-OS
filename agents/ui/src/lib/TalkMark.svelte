<!-- Where a message of the chat came from, and whether its answer went back there: "from Telegram · 9:01" under the owner's words — "by voice, from Telegram ·
     9:07" under those he has spoken —, "answer sent to Telegram · 9:09" under the answer, "answer and 2 files sent to Telegram · 9:09" when files went with it, or
     "not sent to Telegram: …" with "Retry". -->
<script lang="ts">
  import { agents, type MsgMark } from './api';
  import { momentWords, viaName } from './messengers.svelte';
  import { msg } from './state.svelte';
  import { t, tn } from './i18n';
  import { toast } from './toast.svelte';
  let { mark, under }: { mark: MsgMark; /** what it stands under: his words, the answer */ under: 'said' | 'answer' } = $props();
  const via = $derived(viaName(mark.via));
  let busy = $state(false);
  async function again() { if (busy) return; busy = true; try { await agents.messengerAgain(mark.id); } catch (e) { toast(msg(e), 'bad'); } finally { busy = false; } }
</script>

{#if under === 'said'}<div class="talk-mark said" data-talk-from={mark.via}>{t(mark.voice ? 'msgr.voice' : 'msgr.from', { via, time: momentWords(mark.at) })}</div>
{:else if mark.went === 'sent'}{@const p = { via, time: momentWords(mark.went_at ?? mark.at) }}<div class="talk-mark" data-talk-went={mark.cut ? 'cut' : 'sent'}>{mark.cut ? t('msgr.wentCut', p) : mark.files ? tn('msgr.wentFiles', mark.files, p) : t('msgr.went', p)}</div>
{:else if mark.went === 'failed'}<div class="talk-mark bad" data-talk-went="failed" role="status"><span>{t('msgr.notWent', { via, e: mark.error ?? '' })}</span><button type="button" class="xs" disabled={busy} onclick={again}>{busy ? t('msgr.againBusy') : t('msgr.again')}</button></div>{/if}

<style>
  .talk-mark { align-self: flex-start; display: flex; align-items: center; flex-wrap: wrap; gap: 4px 10px; max-width: 100%; min-width: 0; padding: 0 2px; font-size: 11.5px; line-height: 1.4; color: var(--fg-3); overflow-wrap: anywhere; }
  .talk-mark.said { align-self: flex-end; text-align: end; }
  .talk-mark.bad { color: var(--bad); }
  .talk-mark > span { min-width: 0; }
  @media (pointer: coarse) { .talk-mark button { min-height: 44px; } }
</style>
