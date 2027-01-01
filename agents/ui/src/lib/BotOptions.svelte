<!-- "Memory and sleep" of the bot form: the options of the bot's memory in three calm groups, each switch with the one
     sentence of what changes when it is off. The same switches stand on the panel in the headers of their blocks; here they
     carry their parameters too (shown only while the switch is on). Part of the form — creation and "Settings" — saved with
     its button as the object `memory` of the bot record. Under it, "Workspace conversations": the same two controls as the
     panel's block — all conversations or only the ticked ones, and whether the bot may write to those it did not start;
     saved as `access`. The list to tick is on the panel only. -->
<script lang="ts">
  import { flushPct, FLUSH_PCT, type BotMemoryOptions, type BotAccess } from './botContext';
  import { data, modelsFor } from './state.svelte';
  import { t } from './i18n';
  let { value = $bindable(), access = $bindable(), mode = 'dispatcher', creating = false, busy = false, workspace = '', savedModel = '' }: { value: BotMemoryOptions | undefined; access?: Pick<BotAccess, 'conversations' | 'write'>; mode?: 'dispatcher' | 'full'; creating?: boolean; busy?: boolean; workspace?: string; savedModel?: string } = $props();
  const uid = $props.id();
  // the models offered are the ones the proxy of the bot's workspace lists today
  $effect(() => { void data.loadGateCatalog(workspace); });
  // bound to an optional field of the form: the form always gives one (the record's or the defaults)
  const v = $derived(value!);
  type Flag = 'diary' | 'owner_approval' | 'propose_soul' | 'sleep' | 'compress_in_chat' | 'flush' | 'screen';
  /** the hour of the night's sleep, by the owner's clock: a list, not a time field (some locales show AM/PM there) */
  const HOURS = Array.from({ length: 24 }, (_, h) => h);
</script>

{#snippet sw(key: Flag, label: string, off: string)}
  <div class="opt" data-opt={key}>
    <label class="swl"><button type="button" class="switch" class:on={v[key]} role="switch" aria-checked={v[key]} aria-label={label} aria-describedby="{uid}-{key}-h" disabled={busy} onclick={() => (v[key] = !v[key])}></button><b>{label}</b></label>
    <span class="hint" id="{uid}-{key}-h">{off}</span>
  </div>
{/snippet}

<fieldset class="mopts" data-memory-options>
  <legend>{t('bp.set')}</legend>
  <div class="grp" role="group" aria-labelledby="{uid}-g1">
    <div class="gh" id="{uid}-g1">{t('bp.set.g.write')}</div>
    {@render sw('diary', t('bp.set.diary'), t('bp.set.diaryOff'))}
    {#if v.diary}<div class="par inl"><label for="{uid}-days">{t('bp.set.keep1')}</label><input id="{uid}-days" class="n" type="number" min="1" max="3650" step="1" bind:value={v.diary_days} disabled={busy} /><span>{t('bp.set.keep2')}</span></div>{/if}
    {@render sw('owner_approval', t('bp.set.owner'), t('bp.set.ownerOff'))}
    {@render sw('propose_soul', t('bp.set.soul'), t('bp.set.soulOff'))}
    <!-- an entry that reads as an instruction or a command to send data out waits for the owner -->
    {@render sw('screen', t('bp.set.screen'), t('bp.set.screenOff'))}
  </div>
  <div class="grp" role="group" aria-labelledby="{uid}-g2">
    <div class="gh" id="{uid}-g2">{t('bp.set.g.sleep')}</div>
    {@render sw('sleep', t('bp.set.sleep'), t('bp.set.sleepOff'))}
    {#if v.sleep}
      <div class="par" role="radiogroup" aria-labelledby="{uid}-when">
        <span class="pl" id="{uid}-when">{t('bp.set.when')}</span>
        <div class="rad"><span class="rt"><label class="rl"><input type="radio" name="{uid}-when" value="night" bind:group={v.sleep_when} disabled={busy} /> {t('bp.set.night')}</label> <select class="sm tm" aria-label={t('bp.set.hour')} bind:value={v.sleep_hour} disabled={busy || v.sleep_when !== 'night'}>{#each HOURS as h (h)}<option value={h}>{String(h).padStart(2, '0')}:00</option>{/each}</select> <span>{t('bp.set.byClock')}</span></span></div>
        <div class="rad"><span class="rt"><label class="rl"><input type="radio" name="{uid}-when" value="idle" bind:group={v.sleep_when} disabled={busy} /> {t('bp.set.idle')}</label> <span class="nw"><input class="n" type="number" min="50" max="95" step="5" aria-label={t('bp.set.idlePct')} bind:value={v.sleep_idle_pct} disabled={busy || v.sleep_when !== 'idle'} /> %</span></span></div>
      </div>
      <div class="par inl"><label class="pl" for="{uid}-model">{t('bp.set.model')}</label><select id="{uid}-model" class="sm" bind:value={v.sleep_model} disabled={busy}><option value="">{t('bp.set.cheap')}</option>{#each modelsFor('claude', workspace, savedModel, v.sleep_model) as m (m)}<option value={m}>{m}</option>{/each}</select></div>
      <div class="par" role="radiogroup" aria-labelledby="{uid}-apply">
        <span class="pl" id="{uid}-apply">{t('bp.set.apply')}</span>
        <label class="rad"><input type="radio" name="{uid}-apply" value="auto" bind:group={v.sleep_apply} disabled={busy} /><span>{t('bp.set.applyNow')}</span></label>
        <label class="rad"><input type="radio" name="{uid}-apply" value="ask" bind:group={v.sleep_apply} disabled={busy} /><span>{t('bp.set.applyAsk')}</span></label>
        {#if v.sleep_apply === 'ask'}<span class="hint">{t('bp.set.applyAskHint')}</span>{/if}
      </div>
    {/if}
    <!-- the write before compaction and how full the context is when it comes (50–90 %), laid out as the diary's days; a
         value out of bounds is brought to the nearest allowed one when the field is left -->
    {@render sw('flush', t('bp.set.flush'), t('bp.set.flushOff'))}
    {#if v.flush}<div class="par inl"><label for="{uid}-fpct">{t('bp.set.flushAt')}</label><input id="{uid}-fpct" class="n" type="number" min={FLUSH_PCT.min} max={FLUSH_PCT.max} step={FLUSH_PCT.step} data-flush-pct bind:value={v.flush_pct} disabled={busy} onchange={() => (v.flush_pct = flushPct(v.flush_pct))} /><span>%</span></div>{/if}
    {@render sw('compress_in_chat', t('bp.set.compress'), t('bp.set.compressOff'))}
    <div class="opt" data-opt="notify" role="group" aria-labelledby="{uid}-tell">
      <b class="tl" id="{uid}-tell">{t('bp.set.tell')}</b>
      <div class="inl tell">
        <label class="swl"><button type="button" class="switch" class:on={v.notify_chat} role="switch" aria-checked={v.notify_chat} aria-label={`${t('bp.set.tell')}: ${t('bp.set.tellChat')}`} disabled={busy} onclick={() => (v.notify_chat = !v.notify_chat)}></button><span>{t('bp.set.tellChat')}</span></label>
        <label class="swl"><button type="button" class="switch" class:on={v.notify_channel} role="switch" aria-checked={v.notify_channel} aria-label={`${t('bp.set.tell')}: ${t('bp.set.tellChannel')}`} disabled={busy} onclick={() => (v.notify_channel = !v.notify_channel)}></button><span>{t('bp.set.tellChannel')}</span></label>
      </div>
    </div>
  </div>
  <div class="grp" role="radiogroup" aria-labelledby="{uid}-lang">
    <div class="gh" id="{uid}-lang">{t('bp.set.lang')}</div>
    <div class="inl">
      <label class="rad"><input type="radio" name="{uid}-lang" value="owner" bind:group={v.language} disabled={busy} /><span>{t('bp.set.langOwner')}</span></label>
      <label class="rad"><input type="radio" name="{uid}-lang" value="en" bind:group={v.language} disabled={busy} /><span>{t('bp.set.langEn')}</span></label>
    </div>
  </div>
</fieldset>

{#if access}
  {@const a = access}
  <fieldset class="mopts" data-conv-options>
    <legend>{t('bp.src.conversations')}</legend>
    <div class="opt" data-opt="conv_scope">
      <div class="seg cv-seg" role="group" aria-label={t('bp.cv.scope')} aria-describedby="{uid}-cv-h">
        <button type="button" data-scope="all" class:active={a.conversations === 'all'} aria-pressed={a.conversations === 'all'} disabled={busy} onclick={() => (a.conversations = 'all')}>{t('bp.cv.all')}</button>
        <button type="button" data-scope="selected" class:active={a.conversations === 'selected'} aria-pressed={a.conversations === 'selected'} disabled={busy} onclick={() => (a.conversations = 'selected')}>{t('bp.cv.selected')}</button>
      </div>
      <span class="hint flat" id="{uid}-cv-h">{a.conversations === 'all' ? t('bp.say.conversations') : `${t('bp.say.conversationsSel')} ${creating ? t('bp.cvset.selNew') : t('bp.cvset.sel')}`}</span>
      <!-- the white list hides conversations from the bot's tools; it is not a lock, and the form says so as the panel does, in
           the words of the mode chosen in the form -->
      {#if a.conversations === 'selected'}<span class="hint flat" data-conv-nolock={mode}>{t(mode === 'full' ? 'bp.cv.notLockFull' : 'bp.cv.notLock')}</span>{/if}
    </div>
    <div class="opt" data-opt="conv_write">
      <label class="swl"><button type="button" class="switch" class:on={a.write} role="switch" aria-checked={a.write} aria-label={t('bp.cv.write')} aria-describedby="{uid}-cw-h" disabled={busy} onclick={() => (a.write = !a.write)}></button><b>{t('bp.cv.write')}</b></label>
      <span class="hint" id="{uid}-cw-h">{a.write ? t('bp.cv.writeOn') : t('bp.cvset.writeOff')}</span>
    </div>
    {#if !creating}<span class="hint flat">{t('bp.cvset.when')}</span>{/if}
  </fieldset>
{/if}

<style>
  .mopts { border: 0; border-top: 1px solid var(--line-1); margin: 0; padding: 10px 0 0; min-width: 0; display: flex; flex-direction: column; gap: 12px; }
  legend { float: left; width: 100%; padding: 0; margin: 0 0 2px; font-size: 13px; font-weight: 600; color: var(--fg-1); }
  .grp { display: flex; flex-direction: column; gap: 8px; min-width: 0; clear: both; }
  .gh { font-size: 11.5px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-3); }
  .opt { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .swl { display: inline-flex; align-items: center; gap: 9px; cursor: pointer; min-width: 0; }
  .swl b { font-weight: 500; color: var(--fg-1); overflow-wrap: anywhere; min-width: 0; }
  .tl { font-weight: 500; color: var(--fg-1); }
  .hint { font-size: 11.5px; color: var(--fg-3); line-height: 1.4; overflow-wrap: anywhere; padding-left: 45px; }
  .par { display: flex; flex-direction: column; gap: 4px; padding-left: 45px; min-width: 0; font-size: 12.5px; color: var(--fg-2); }
  .par .hint { padding-left: 0; }
  .par.inl, .inl { flex-direction: row; display: flex; align-items: center; gap: 6px 10px; flex-wrap: wrap; }
  .pl { color: var(--fg-3); }
  .rad { display: flex; align-items: flex-start; gap: 7px; cursor: pointer; min-width: 0; line-height: 1.4; }
  .rad input[type="radio"] { margin: 2px 0 0; flex: none; }
  .rad > span { min-width: 0; overflow-wrap: anywhere; }
  .rt { display: inline-flex; align-items: center; gap: 4px 6px; flex-wrap: wrap; min-width: 0; }
  .rl { display: inline-flex; align-items: center; gap: 7px; cursor: pointer; }
  .rl input[type="radio"] { margin: 0; flex: none; }
  .nw { display: inline-flex; align-items: center; gap: 6px; white-space: nowrap; }
  select.tm { width: auto; }
  input.n { width: 64px; text-align: center; padding: 0 6px; height: 28px; }
  .tell { padding-left: 0; gap: 6px 16px; }
  .hint.flat { padding-left: 0; }
  /* "All conversations / Only selected": the app's segmented switch; a longer language wraps inside its
  button */
  .cv-seg { align-self: flex-start; max-width: 100%; }
  .cv-seg button { min-width: 0; height: auto; min-height: 26px; padding: 3px 10px; line-height: 1.25; white-space: normal; }
  @media (pointer: coarse) { .rad { min-height: 44px; align-items: center; } .rad input[type="radio"] { margin-top: 0; } .hint, .par { padding-left: 52px; } .par .hint, .hint.flat { padding-left: 0; } input.n { height: 44px; } .par select { min-height: 44px; } .rad { align-items: center; } .rl { min-height: 44px; } }
</style>
