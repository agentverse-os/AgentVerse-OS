<!-- "Settings → Voice", the block of the conversations by voice: the switch with what it means, the limits, the day's time. The voice through the
     gate has a switch of its own, which takes the owner's word back, and one voice for all chats that are no bots'. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { agents } from './api';
  import { talk } from './talk.svelte';
  import { toast } from './toast.svelte';
  import { t } from './i18n';
  import { data } from './state.svelte';
  import VoicePick from './VoicePick.svelte';
  import './talk.css';
  const uid = $props.id();
  // any chat of a workspace that runs lends its line for a voice to be tried. (Not an owner's server: its adapter leads no voice)
  const at = $derived.by(() => { for (const p of data.running) { const s = p.reachable === false || p.kind === 'host' ? undefined : p.sessions?.find((x) => x.alive) ?? p.sessions?.[0]; if (s) return { ws: p.name, session: s.id }; } return null; });
  let busy = $state(false); let error = $state('');
  let minutes = $state(60); let silence = $state(2);
  const take = () => { if (talk.settings) { minutes = talk.settings.minutes; silence = Math.round(talk.settings.silence / 6) / 10; } };
  onMount(async () => { try { talk.settings = await agents.talkGet(); take(); } catch (e) { error = e instanceof Error ? e.message : String(e); } });
  const changed = $derived(!!talk.settings && (minutes !== talk.settings.minutes || Math.round(silence * 60) !== talk.settings.silence));
  const ok = $derived(Number.isInteger(minutes) && minutes >= 5 && minutes <= 720 && silence >= 0.5 && silence <= 30);
  async function save(patch: { on?: boolean; live?: boolean; voice?: string; minutes?: number; silence?: number }) {
    if (busy) return; busy = true; error = '';
    try { talk.settings = await agents.talkPut(patch); take(); toast(t('toast.saved')); } catch (e) { error = e instanceof Error ? e.message : String(e); }
    finally { busy = false; }
  }
</script>
<div class="card-s fs talk-set" style="max-width: 760px" data-talk-settings>
  <h3>{t('talk.set.title')}</h3>
  <p class="muted sm">{t('talk.set.intro')}</p>
  {#if error}<div class="load-error" role="alert"><span>{error}</span></div>{/if}
  {#if talk.settings}
    <label class="row ts-on"><input type="checkbox" role="switch" checked={talk.settings.on} disabled={busy} onchange={(e) => { const el = e.currentTarget; void save({ on: el.checked }).then(() => { el.checked = !!talk.settings?.on; }); }} /><span>{t('talk.set.on')}</span></label>
    <p class="sm ts-who">{t('talk.ask.who')}</p>
    <fieldset class="frm" disabled={busy}>
      <span>{t('talk.set.minutes')}<div class="hint">{t('talk.set.used', { n: Math.round(talk.settings.used / 60) })}</div></span>
      <input class="sm" type="number" min="5" max="720" step="5" aria-label={t('talk.set.minutes')} bind:value={minutes} />
      <span>{t('talk.set.silence')}<div class="hint">{t('talk.set.silenceHint')}</div></span>
      <input class="sm" type="number" min="0.5" max="30" step="0.5" aria-label={t('talk.set.silence')} bind:value={silence} />
    </fieldset>
    <div class="row"><button class="sm primary" disabled={busy || !changed || !ok} onclick={() => save({ minutes, silence: Math.round(silence * 60) })}>{t('common.save')}</button></div>
    {#if talk.settings.voices}
      <div class="ts-gate" data-talk-gate>
        <h4>{t('tl.set.title')}</h4>
        <p class="muted sm">{t('tl.set.intro')}</p>
        <label class="row ts-on"><input type="checkbox" role="switch" checked={!!talk.settings.live} disabled={busy} onchange={(e) => { const el = e.currentTarget; void save({ live: el.checked }).then(() => { el.checked = !!talk.settings?.live; }); }} /><span>{t('tl.set.on')}</span></label>
        <p class="sm ts-who">{t('tl.ask.screen')} {t('tl.set.common')}</p>
        <div class="ts-lbl" id="{uid}-v">{t('tl.set.voice')}<div class="hint">{t('tl.set.voiceHint')}</div></div>
        <VoicePick voice={talk.settings.voice ?? ''} voices={talk.settings.voices} {at} say={t('tl.voice.sayChat')} {busy} labelledby="{uid}-v" onpick={(v) => void save({ voice: v })} />
      </div>
    {/if}
  {/if}
</div>
