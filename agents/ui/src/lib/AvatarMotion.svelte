<!-- How the bots' avatars move: the mode — as the system says, always, off — and how often, once in 3 to 10 seconds; one sentence of
     what happens now and why. The settings are the device's, with the rest of "Appearance" (prefs.svelte.ts `avatarMotion`,
     `avatarEvery`), and hold at once wherever avatars are shown (avatarLife.ts `lifeSettings`), in another tab too. `form` — the block
     stands in a bot's form (BotAvatarField.svelte): it says the settings are for every bot. -->
<script lang="ts">
  import { prefs } from './prefs.svelte';
  import { MOTIONS, EVERY } from './avatarLife';
  import { t, tn } from './i18n';
  let { form = false }: { form?: boolean } = $props();
  const uid = $props.id();
  // the system's wish of less motion, as it is now (prefs.svelte.ts; the sentence below tells the owner why the avatars stand)
  const sysReduced = $derived(prefs.systemCalm);
  /** In a bot's form these are the device's settings, not the bot's: Enter on one of them does not save the bot (the form's implicit
   *  submission) */
  const keep = (e: KeyboardEvent) => { if (form && e.key === 'Enter') e.preventDefault(); };
  const off = $derived(prefs.avatarMotion === 'off');
  // "off" while the system asks for less motion: no trick is shown when asked for either — the system's wish is above it
  // (avatarLife.ts `reduced`)
  const say = $derived(off ? (sysReduced ? t('life.offCalm') : t('life.off')) : prefs.avatarMotion === 'always' ? t('life.always') : sysReduced ? t('life.reduced') : t('life.system'));
</script>

<div class="avatar-motion">
  <span class="am-label" id="{uid}-l">{form ? t('life.titleForm') : t('life.title')}</span>
  <div class="am-modes radio-options" role="radiogroup" aria-labelledby="{uid}-l">
    {#each MOTIONS as m (m)}
      <label class:selected={prefs.avatarMotion === m}>
        <input type="radio" name="{uid}-motion" value={m} data-life-mode={m} checked={prefs.avatarMotion === m} onchange={() => prefs.set('avatarMotion', m)} onkeydown={keep} />
        {t(`life.mode.${m}`)}
      </label>
    {/each}
  </div>
  <div class="am-every">
    <input type="range" min={EVERY.min} max={EVERY.max} step="1" value={prefs.avatarEvery} data-life-every disabled={off}
      aria-label={t('life.every')} aria-valuetext={tn('life.everyWords', prefs.avatarEvery)}
      oninput={(e) => prefs.set('avatarEvery', Number(e.currentTarget.value))} onkeydown={keep} />
    <span class="am-out" data-life-out aria-hidden="true">{t('life.everyShort', { n: prefs.avatarEvery })}</span>
  </div>
  <p class="am-say" data-life-say>{say} {t('life.rule')}</p>
</div>

<style>
  .avatar-motion { display: grid; gap: 10px; min-width: 0; }
  .am-label { font-size: 12.5px; font-weight: 600; color: var(--fg-2); }
  /* the modes as the other choices of "Appearance" (Appearance.svelte .radio-options); a scheme that
     reshapes those (appearance.css: Retro 95, Retro Terminal) reshapes these too — hence the low weight of
     the rules here */
  .am-modes { display: flex; flex-wrap: wrap; gap: 8px; }
  :where(.am-modes) label { display: inline-flex; align-items: center; gap: 7px; min-height: 36px; padding: 6px 10px; cursor: pointer; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-3); }
  :where(.am-modes) label.selected { border-color: var(--accent); background: var(--accent-soft); }
  :where(.am-modes) input { margin: 0; flex: none; }
  .am-every { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; min-width: 0; }
  .am-every input { flex: 1 1 160px; min-width: 0; max-width: 380px; }
  .am-every input:disabled { opacity: .5; }
  .am-out { flex: none; min-width: 92px; font-size: 13px; font-weight: 600; font-variant-numeric: tabular-nums; }
  .am-say { margin: 0; color: var(--fg-3); font-size: 12.5px; line-height: 1.45; max-width: 64ch; }
  @media (pointer: coarse), (max-width: 599px) { :where(.am-modes) label { min-height: 44px; } }
</style>
