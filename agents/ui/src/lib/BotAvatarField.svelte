<!-- The avatar of the bot form. Over it the portrait being composed, 84 px, the character's name and "set · colour" with what it wears;
     the sets as plates — the set's first character in the colour shown, its name, how many characters —, wrapping; the characters of the
     open set in a grid; the colours by palette, a row each — the palette's name on the left, its colours wrapping —, in two columns while
     the field is wide enough (narrower than 334 px: the name over the colours; no strip that scrolls sideways any more); "Backdrop and
     accessory" and "Your own picture" as before. The sets and their order are bots.ts's (`SET_ORDER`, `SETS`) through `data.faceSets()` —
     the sets the service takes (the animals only when its health names `avatar_beasts`): a set added there comes here with no change of
     the form. A bot whose avatar is of a set not offered (an animal on a service of before, which refuses any change of such a bot) opens
     on the first set offered, and the field says so. What the field shows — the set, the colour of the characters, what is chosen to stand
     behind and to wear, whether that is open, a picture on its way — lives in `av`, a part of the form's state: a view made anew shows it
     as it was, and "Undo changes" puts it back with the avatar. A picture goes to the service as soon as it is picked (before the save, as
     before) and the answer lands in the form's state, wherever the form is shown by then. "Show the move" plays the chosen character's own
     trick in the portrait once, "Show the set’s moves" the set's one after another; at the end the moves of every bot's avatar, as
     "Settings → Appearance" sets them (AvatarMotion.svelte). -->
<script module lang="ts">
  import { parseAvatar as parse, setOf as setOfFace, type Color, type FaceSet, type Backdrop, type Accessory } from './bots';
  /** What the field shows besides the avatar itself */
  export type AvUi = { shown: Color; gallery: FaceSet; back: Backdrop; acc: Accessory; dressOpen: boolean; uploading: boolean };
  /** The field as it opens for an avatar: its colour and set, what it wears, open when it wears something; the soft ones in blue for
   *  none */
  export function avUiOf(avatar: string | null | undefined): AvUi {
    const a = parse(avatar); const face = a?.kind === 'face' ? a : null;
    return { shown: face ? face.color : 'blue', gallery: face ? setOfFace(face.face) : 'soft', back: face ? face.backdrop : 'none', acc: face ? face.accessory : 'none', dressOpen: !!face && (face.backdrop !== 'none' || face.accessory !== 'none'), uploading: false };
  }
</script>
<script lang="ts">
  import { SETS, PALETTES, PALETTE, faceAvatar, parseAvatar, setOf, backdropsFor, accessoriesFor, faceHint, faceTrick, type Face, type BotField } from './bots';
  import { agents } from './api';
  import { data, msg } from './state.svelte';
  import { showTrick } from './avatarLife';
  import { t, tn } from './i18n';
  import Icon from './Icon.svelte';
  import BotAvatar from './BotAvatar.svelte';
  import { radioKeys, leftGroup } from './radioKeys';
  import { prefs } from './prefs.svelte';
  import AvatarMotion from './AvatarMotion.svelte';
  /** `f` — the form's fields (the avatar is written into it); `av` — what the field shows; `errs` — the form's words at its fields (the
   *  avatar's: a picture that is not taken, a save refused about it); `labelId` — the id of the field's label; `said` — the field the words over
   *  the form's buttons are about (a save refused): then the field's own words are not a second alert */
  let { f, av, errs, busy = false, uid, labelId, said = null }: { f: { avatar: string }; av: AvUi; errs: Partial<Record<BotField, string>>; busy?: boolean; uid: string; labelId: string; said?: BotField | null } = $props();
  const a = $derived(parseAvatar(f.avatar));
  const cur = $derived(a?.kind === 'face' ? a.face : null);
  const backs = $derived(cur ? backdropsFor(cur) : []);
  const accs = $derived(cur ? accessoriesFor(cur) : []);
  const dressLabel = $derived(backs.length && accs.length ? t('bots.f.dress') : backs.length ? t('bots.f.dressBack') : t('bots.f.dressAcc'));
  /** The sets the field offers — the service's (state.svelte.ts `faceSets`: "Animals" only when its health names `avatar_beasts`) — and the one
   *  the gallery shows: the one chosen, or the first offered while that one is not — a bot whose animal a service of before does not take opens
   *  on a set the service takes, its portrait still the avatar it has; and the field says why its changes would not be saved (a service of
   *  before checks the whole record) */
  const sets = $derived(data.faceSets());
  const shown = $derived(sets.includes(av.gallery) ? av.gallery : sets[0]);
  const refused = $derived(cur !== null && data.faceSetRefused(setOf(cur)));
  /** the words of the chosen character's own trick, under its name ("Its own trick: …") */
  const trick = $derived(cur ? faceTrick(cur) : null);
  /** what the chosen character wears, by name */
  const worn = $derived(a?.kind === 'face' ? [a.backdrop !== 'none' ? t(`bots.back.${a.backdrop}`) : '', a.accessory !== 'none' ? t(`bots.acc.${a.accessory}`) : ''].filter(Boolean) : []);
  let big = $state<HTMLElement | null>(null);
  let fileInput = $state<HTMLInputElement | null>(null);
  /** A character in a colour with what is chosen of what fits it */
  const dressed = (face: Face, color: Color = av.shown, b: Backdrop = av.back, x: Accessory = av.acc) => faceAvatar(face, color, backdropsFor(face).includes(b) ? b : 'none', accessoriesFor(face).includes(x) ? x : 'none');
  /** A character is chosen; it shows its own trick once, so that the owner sees what is chosen */
  function pickFace(face: Face, e: MouseEvent) { f.avatar = dressed(face); delete errs.avatar; showTrick(e.currentTarget as Element); }
  function pickColor(c: Color) { av.shown = c; if (cur) f.avatar = dressed(cur); }
  function pickBack(b: Backdrop) { av.back = b; if (cur) f.avatar = dressed(cur); }
  /** An accessory is chosen: the portrait shows a trick in it, so that the owner sees it stays on */
  function pickAcc(x: Accessory) { av.acc = x; if (!cur) return; f.avatar = dressed(cur); if (x !== 'none') showTrick(big); }
  /** The owner's own picture: PNG, JPEG or WebP up to 512 KB; sent at once, its answer written into the form's state (`f`, `av`, `errs` are the
   *  state's, not this field's: a view made anew meanwhile shows the answer) — into the fields the form had when it was sent: "Undo changes"
   *  meanwhile gives the form its record's fields anew, and the picture that comes after it does not come back into the form, nor the words of
   *  one refused */
  async function upload(e: Event) {
    const inp = e.currentTarget as HTMLInputElement; const file = inp.files?.[0]; inp.value = ''; if (!file) return;
    if (!['image/png', 'image/jpeg', 'image/webp'].includes(file.type)) { errs.avatar = t('bots.f.badType'); return; }
    if (file.size > 512 * 1024) { errs.avatar = t('bots.f.tooBig'); return; }
    av.uploading = true; delete errs.avatar;
    const into = f;
    try { const r = await agents.botAvatarUpload(file); if (f === into) f.avatar = r.avatar; }
    catch (err) { if (f === into) errs.avatar = msg(err); }
    finally { av.uploading = false; }
  }
  // the plates of the sets: one choice — one stop of the Tab key, the arrows go through them, Space or Enter opens one (radioKeys.ts);
  // the stop is the plate open (`shown`): a set of the bot's that is not offered leaves it on the first one, not on none
  let rove = $state<string | null>(null);
  // "Show the move" and "Show the set’s moves": a trick the owner asks for — shown with the moves "off" too; not while the system asks
  // for less motion and the owner did not say "always" (prefs.svelte.ts `tricksShown`, avatarLife.ts `showTrick`), and the buttons are
  // not there then. The set's characters do theirs one after another, 1.2 s apart; a press again, another set or the field gone stops it
  let touring = $state(false);
  let facesEl = $state<HTMLElement | null>(null);
  let tourAt = 0;
  let tourTimer: ReturnType<typeof setTimeout> | undefined;
  function tourStep() {
    const els = facesEl ? [...facesEl.querySelectorAll<HTMLElement>('button.pick .bot-ava')] : [];
    if (!touring || !prefs.tricksShown || tourAt >= els.length) { touring = false; return; }
    showTrick(els[tourAt++]); tourTimer = setTimeout(tourStep, 1200);
  }
  function tour() { clearTimeout(tourTimer); touring = !touring; tourAt = 0; if (touring) tourStep(); }
  function pickSet(s: FaceSet) { av.gallery = s; if (touring) { clearTimeout(tourTimer); touring = false; } }
  $effect(() => () => clearTimeout(tourTimer));
</script>

<div class="avfield" data-avatar-field>
  <div class="avhead">
    <span class="avprev" bind:this={big} data-preview>{#if a}<BotAvatar avatar={f.avatar} size={84} amp={0.4} />{:else}<span class="avnone"><Icon name="bot" size="l" /></span>{/if}</span>
    <div class="avwho" data-avatar-who>
      {#if !a}<b>{t('bf.av.none')}</b><small>{t('bf.av.noneHint')}</small>
      {:else if a.kind === 'image'}<b>{t('bf.av.own')}</b><small>{t('bf.av.ownHint')}</small>
      {:else}<b data-avatar-name>{t(`bots.face.${a.face}`)}</b><small data-avatar-what>{[t(`bots.set.${setOf(a.face)}`), t(`bots.color.${a.color}`), ...(worn.length ? [worn.join(', ')] : [])].join(' · ')}</small>{#if trick}<small data-avatar-trick>{t('bots.trickOf', { trick })}</small>{/if}{/if}
      {#if a && prefs.tricksShown}<button type="button" class="sm show-move" data-show-move onclick={() => showTrick(big)}><Icon name="play" size="s" /> {t('life.show')}</button>{/if}
    </div>
  </div>
  {#if refused}<p class="av-unknown" id="{uid}-av-unknown" data-avatar-unknown>{t('bots.set.unknown')}</p>{/if}
  <!-- the sets: the first character of each in the colour shown, its name, how many characters it has (the avatar inside a plate carries
       `data-set` too: a check picks the set by `button[data-set=…]`). A character's button is named by its name and its trick where it
       has words (bots.ts faceHint: "fox cub — wags its tail"), its hint the same -->
  <div class="sets" role="radiogroup" aria-label={t('bots.f.sets')} aria-describedby={refused ? `${uid}-av-unknown` : undefined} tabindex="-1" onkeydown={radioKeys} onfocusout={(e) => { if (leftGroup(e)) rove = null; }} data-sets>
    {#each sets as s (s)}
      <button type="button" class="set" role="radio" aria-checked={shown === s} tabindex={(rove ?? shown) === s ? 0 : -1} data-set={s} aria-label={tn('bf.av.setN', SETS[s].length, { set: t(`bots.set.${s}`) })} disabled={busy} onfocus={() => (rove = s)} onclick={() => pickSet(s)}><BotAvatar avatar={faceAvatar(SETS[s][0], av.shown)} size={24} /><span class="sn">{t(`bots.set.${s}`)}</span><small aria-hidden="true">{SETS[s].length}</small></button>
    {/each}
  </div>
  <div class="faces" role="group" aria-labelledby={labelId} data-gallery={shown} bind:this={facesEl}>
    {#each SETS[shown] as face (face)}<button type="button" class="pick" class:on={a?.kind === 'face' && a.face === face} data-face={face} aria-pressed={a?.kind === 'face' && a.face === face} aria-label={faceHint(face)} title={faceHint(face)} disabled={busy} onclick={(e) => pickFace(face, e)}><BotAvatar avatar={dressed(face)} size={40} /></button>{/each}
    {#if a?.kind === 'image'}<span class="pick on own-shown"><BotAvatar avatar={f.avatar} size={40} title={t('bots.f.own')} /></span>{/if}
  </div>
  <!-- the colours by palette: a row each, its name on the left, the colours wrapping; two columns from 330 px a column -->
  <div class="pals" role="group" aria-label={t('bots.f.colors')}>
    {#each PALETTES as p (p.id)}<div class="pal" role="group" aria-label={t(`bots.palette.${p.id}`)} data-palette={p.id}>
      <span class="pal-n" aria-hidden="true">{t(`bots.palette.${p.id}`)}</span>
      <div class="sw">{#each p.colors as c (c)}<button type="button" class="swatch-c" class:on={av.shown === c && a?.kind !== 'image'} data-color={c} aria-pressed={av.shown === c && a?.kind !== 'image'} aria-label={t(`bots.color.${c}`)} title={t(`bots.color.${c}`)} style="--c1: {PALETTE[c].from}; --c2: {PALETTE[c].to}" disabled={busy} onclick={() => pickColor(c)}></button>{/each}</div>
    </div>{/each}
  </div>
  <div class="more">
    {#if backs.length || accs.length}<button type="button" class="sm dress-t" class:open={av.dressOpen} data-dress-toggle aria-expanded={av.dressOpen} aria-controls={av.dressOpen ? `${uid}-dress` : undefined} disabled={busy} onclick={() => (av.dressOpen = !av.dressOpen)}><Icon name="chevD" size="s" /> {dressLabel}{#if worn.length}<span class="dress-sum">· {worn.join(' · ')}</span>{/if}</button>{/if}
    <input bind:this={fileInput} type="file" accept="image/png,image/jpeg,image/webp" hidden onchange={upload} />
    <button type="button" class="sm own" disabled={busy || av.uploading} onclick={() => fileInput?.click()}><Icon name="upload" size="s" /> {av.uploading ? t('bots.f.uploading') : t('bots.f.own')}</button>
    {#if prefs.tricksShown}<button type="button" class="sm tour" data-show-set onclick={tour}><Icon name={touring ? 'square' : 'play'} size="s" /> {touring ? t('life.tourStop') : t('life.tour')}</button>{/if}
  </div>
  {#if av.dressOpen && cur && (backs.length || accs.length)}
    <div class="dress" id="{uid}-dress" data-dress>
      {#if backs.length}<div class="drow"><span class="dl" id="{uid}-back">{t('bots.f.backdrop')}</span><div class="opts" role="group" aria-labelledby="{uid}-back">
        {#each backs as b (b)}<button type="button" class="opt" class:on={a?.kind === 'face' && a.backdrop === b} data-backdrop={b} aria-pressed={a?.kind === 'face' && a.backdrop === b} aria-label={t(`bots.back.${b}`)} title={t(`bots.back.${b}`)} disabled={busy} onclick={() => pickBack(b)}><BotAvatar avatar={dressed(cur, av.shown, b)} size={32} /></button>{/each}
      </div></div>{/if}
      {#if accs.length}<div class="drow"><span class="dl" id="{uid}-wear">{t('bots.f.accessory')}</span><div class="opts" role="group" aria-labelledby="{uid}-wear">
        {#each accs as x (x)}<button type="button" class="opt" class:on={a?.kind === 'face' && a.accessory === x} data-accessory={x} aria-pressed={a?.kind === 'face' && a.accessory === x} aria-label={t(`bots.acc.${x}`)} title={t(`bots.acc.${x}`)} disabled={busy} onclick={() => pickAcc(x)}><BotAvatar avatar={dressed(cur, av.shown, av.back, x)} size={32} /></button>{/each}
      </div></div>{/if}
    </div>
  {/if}
  <span class="hint">{t('bots.f.avatarHint')}</span>
  {#if errs.avatar}<div class="ferr" role={said === 'avatar' ? undefined : 'alert'} data-field="avatar" id="{uid}-err-avatar">{errs.avatar}</div>{/if}
  <!-- how every bot's avatar moves: the settings of "Settings → Appearance", here too -->
  <AvatarMotion form />
</div>

<style>
  /* A character shows its trick past its button: nothing clips it */
  .avfield { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; min-width: 0; container: avfield / inline-size; }
  .avhead { display: flex; align-items: center; gap: 14px; min-width: 0; }
  .avprev { flex: none; display: grid; place-items: center; width: 104px; height: 104px; border-radius: 24px; background: var(--bg-3); line-height: 0; }
  .avnone { color: var(--fg-3); opacity: .7; }
  .avwho { display: grid; gap: 4px; min-width: 0; }
  .avwho b { font-size: 15px; font-weight: 600; color: var(--fg-1); overflow-wrap: anywhere; }
  .avwho small { color: var(--fg-3); font-size: 12px; line-height: 1.4; overflow-wrap: anywhere; }
  .av-unknown { margin: 0; color: var(--warn-text, var(--warn)); font-size: 12px; line-height: 1.4; overflow-wrap: anywhere; }
  .sets { display: flex; flex-wrap: wrap; gap: 6px; min-width: 0; outline: none; }
  .set { display: inline-flex; align-items: center; gap: 6px; height: 32px; min-width: 0; max-width: 100%; padding: 0 12px 0 5px; border-radius: 999px; border: 1px solid var(--line-2); background: transparent; color: var(--fg-2); font-size: 12.5px; white-space: nowrap; overflow: visible; }
  .set:hover:not(:disabled) { background: var(--bg-3); color: var(--fg-1); }
  .set small { color: var(--fg-3); font-size: 11.5px; font-variant-numeric: tabular-nums; }
  .set[aria-checked="true"] { background: var(--accent-soft); border-color: transparent; color: var(--accent); font-weight: 600; }
  .set[aria-checked="true"] small { color: inherit; opacity: .75; }
  .faces { display: grid; grid-template-columns: repeat(auto-fill, minmax(58px, 1fr)); gap: 6px; }
  .pick { height: 58px; padding: 0; border-radius: 14px; border: 1px solid var(--line-1); background: transparent; display: grid; place-items: center; overflow: visible; }
  .pick:hover:not(:disabled) { background: var(--bg-3); }
  .pick.on { background: var(--accent-soft); border-color: rgb(var(--accent-rgb) / .7); box-shadow: inset 0 0 0 1px rgb(var(--accent-rgb) / .7); }
  .own-shown { display: grid; }
  /* a palette a row: its name in 66 px on the left, the colours wrapping; two columns while each has 330 px; a field narrower than 334 px
     puts the name over the colours. A colour: a circle of 24 px in a target as big as a button */
  .pals { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 330px), 1fr)); gap: 2px 24px; }
  .pal { display: grid; grid-template-columns: 66px minmax(0, 1fr); align-items: center; gap: 2px 4px; min-width: 0; }
  .pal-n { font-size: 11.5px; line-height: 1.25; color: var(--fg-3); overflow-wrap: anywhere; }
  @container avfield (max-width: 333.98px) { .pal { grid-template-columns: minmax(0, 1fr); } }
  .sw { display: flex; flex-wrap: wrap; min-width: 0; }
  .swatch-c { width: 32px; height: 32px; padding: 0; border: 0; border-radius: 50%; background: transparent; display: grid; place-items: center; }
  .swatch-c::before { content: ""; width: 24px; height: 24px; border-radius: 50%; background: linear-gradient(135deg, var(--c1), var(--c2)); box-shadow: inset 0 0 0 1px rgb(0 0 0 / .14); }
  .swatch-c:hover:not(:disabled) { background: var(--bg-3); }
  .swatch-c.on::before { box-shadow: 0 0 0 2px var(--bg-2), 0 0 0 4px var(--fg-1); }
  .more { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
  .dress-t { display: inline-flex; align-items: center; gap: 6px; color: var(--fg-2); }
  .dress-t :global(svg) { transform: rotate(-90deg); transition: transform var(--dur); }
  .dress-t.open :global(svg) { transform: none; }
  .dress-sum { color: var(--fg-3); font-weight: 400; }
  /* "Show the move" under the words of the portrait, "Show the set’s moves" beside "Your own picture" */
  .show-move { justify-self: start; }
  .show-move, .tour { display: inline-flex; align-items: center; gap: 6px; color: var(--fg-2); }
  /* the backdrop and the accessory: each choice is the chosen character wearing it */
  .dress { display: grid; gap: 8px; padding: 10px; border: 1px solid var(--line-1); border-radius: var(--r-2); background: var(--bg-4); min-width: 0; }
  .drow { display: grid; gap: 4px; min-width: 0; }
  .dl { font-size: 11.5px; color: var(--fg-3); }
  .opts { display: flex; flex-wrap: wrap; gap: 6px; min-width: 0; }
  .opt { width: 48px; height: 48px; padding: 0; border-radius: 12px; border: 1px solid var(--line-1); background: transparent; display: grid; place-items: center; overflow: visible; }
  .opt.on { background: var(--accent-soft); border-color: rgb(var(--accent-rgb) / .7); }
  .hint { font-size: 11.5px; color: var(--fg-3); line-height: 1.4; overflow-wrap: anywhere; }
  .ferr { font-size: 12px; color: var(--bad); line-height: 1.4; overflow-wrap: anywhere; min-width: 0; }
  /* a finger, or a window as narrow as a phone: every target 44 px */
  @media (pointer: coarse), (max-width: 599px) {
    .set, .dress-t, .own, .show-move, .tour { min-height: 44px; }
    .swatch-c { width: 44px; height: 44px; }
  }
</style>
