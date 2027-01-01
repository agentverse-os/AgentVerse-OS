<!-- A bot's avatar: mandatory, the same wherever the bot speaks or is named — a drawn character in its colour or the
     owner's own picture. `mark` puts the bot's state in the corner: waiting for the owner, working. The ring of the mark
     takes the colour of what it stands on (`--ring`, the panel by default). `data-look` names the drawn character and
     `data-set` its set (bots.ts SETS) for the styles of the moves (`data-face` is the form's picker button). A tile keeps
     its rounded square; a celestial body is a round sky, a pixel sprite and a soft creature are their silhouette alone — no
     tile, no rounding, nothing clipped. `live` — the bot whose avatar this is, `state` — its state
     (`data.botStatus(b).kind`): the avatar then comes alive now and then (avatarLife.ts) — a trick of the whole body or a
     small move; without `live`, and below 20 px, it stays still. A drawn character may stand on a backdrop and wear an
     accessory (bots.ts avatarMarkup, faces/dress.ts): they are part of its drawing and make every move with it; `data-back`
     / `data-acc` name them. -->
<script lang="ts">
  import { parseAvatar, avatarMarkup, faceBox, setOf, worn } from './bots';
  import { avatarLife, LIVE_MIN_SIZE } from './avatarLife';
  import './faces/sea.css';
  import './faces/sign.css';
  import './faces/blok.css';
  import './faces/beast.css';
  import { agents } from './api';
  import Icon from './Icon.svelte';
  let { avatar, size = 32, mark = null, title = '', cls = '', live = null, state: botState = null, amp = null, compact = null }: { avatar: string | null | undefined; size?: number; mark?: string | null; title?: string; cls?: string; live?: string | null; state?: string | null; amp?: number | null; compact?: boolean | null } = $props();
  const uid = $props.id();
  const a = $derived(parseAvatar(avatar));
  const set = $derived(a?.kind === 'face' ? setOf(a.face) : undefined);
  const dress = $derived(a?.kind === 'face' ? worn(a) : null);
  let broken = $state(false);
  $effect(() => { void avatar; broken = false; });
</script>

<!-- `--tamp`: how high a trick goes. Up to 40 px — rows of a list, the tree, a strip — a jump lifts the drawing about a
     third of the avatar and no move paints past half of it above, so the text of the row above stays clear. `amp` sets it
     for a place that knows its room: the head of a chat has none above it, the portrait has plenty. `compact` — the
     drawing for a row of a list whatever its size (a celestial body larger and without stars); by default up to 32 px. -->
<span class="bot-ava {cls}" data-avatar={avatar || undefined} data-look={a?.kind === 'face' ? a.face : undefined} data-set={set} data-back={dress && dress.backdrop !== 'none' ? dress.backdrop : undefined} data-acc={dress && dress.accessory !== 'none' ? dress.accessory : undefined} use:avatarLife={live && size >= LIVE_MIN_SIZE ? { id: live, state: botState } : null} style="--ava: {size}px; --tamp: {amp ?? (size <= 40 ? 0.5 : 1)}" title={title || undefined} role={title ? 'img' : undefined} aria-label={title || undefined} aria-hidden={title ? undefined : 'true'}>
  {#if a?.kind === 'face'}<svg viewBox={faceBox(a.face)} aria-hidden="true">{@html avatarMarkup(a, `bot-g-${uid}`, compact ?? size <= 32, size <= 20)}</svg>
  {:else if a?.kind === 'image' && !broken}<span class="pic"><img class="k-root" src={agents.botAvatarUrl(a.hash)} alt="" loading="lazy" decoding="async" draggable="false" onerror={() => (broken = true)} /></span>
  {:else}<span class="ph"><Icon name="bot" size={size >= 28 ? 'm' : 's'} /></span>{/if}
  {#if mark === 'waiting' || mark === 'working'}<i class="mark {mark}"></i>{/if}
</span>

<style>
  .bot-ava { position: relative; display: inline-block; flex: none; width: var(--ava); height: var(--ava); vertical-align: middle; line-height: 0; }
  .bot-ava svg, .bot-ava .pic, .bot-ava img, .bot-ava .ph { display: block; width: 100%; height: 100%; }
  /* the tile and the owner's picture are rounded squares; the other sets are their silhouette, nothing of it clipped */
  .bot-ava[data-set='tile'] svg, .bot-ava img, .bot-ava .ph { border-radius: 27.5%; }
  .bot-ava:not([data-set='tile']) svg { overflow: visible; }
  .bot-ava[data-set='pixel'] svg { shape-rendering: crispEdges; }
  .bot-ava img { object-fit: cover; background: var(--bg-3); user-select: none; -webkit-user-drag: none; }
  .bot-ava .ph { display: grid; place-items: center; background: var(--bg-3); color: var(--fg-3); border: 1px dashed var(--line-3); }
  /* the state in the corner, ringed by the colour it stands on; it stays where it is while the avatar moves */
  .mark { position: absolute; right: -3px; bottom: -3px; width: max(7px, 30%); height: max(7px, 30%); max-width: 10px; max-height: 10px; border-radius: 50%; box-shadow: 0 0 0 2px var(--ring, var(--bg-1)); }
  .mark.waiting { background: var(--warn); }
  .mark.working { background: var(--accent); animation: pulse 1.4s ease-in-out infinite; }
  @media (prefers-reduced-motion: reduce) { .mark.working { animation: none; } }

  /* Life: one run of a move while `data-anim` is on the avatar — avatarLife.ts puts it there now and then and takes it off.
     A trick (jump, flip, roll, dance, peek, stretch, own) moves the whole picture — the svg or the box of the owner's
     picture, squashed from its feet — and turns `k-root` inside about the middle; a small move (blink, blink2, glance,
     pass) shifts a part. The parts are groups of the drawing (bots.ts). Lengths in the moves of parts are units of the
     drawing's box, so a move is the same at any size of the avatar; a trick's are shares of the avatar. A sprite moves
     frame by frame, a whole pixel at a time (8.333 % of its box). Only transform and opacity change. The attribute and the
     drawing come at run time, hence the rules and their keyframes are global ones. */
  :global(.bot-ava[data-anim]) { z-index: 6; }
  :global(.bot-ava[data-set='tile'][data-anim] > svg) { overflow: visible; }
  :global(.bot-ava > svg), :global(.bot-ava > .pic) { transform-origin: 50% 100%; }
  :global(.bot-ava .k-root) { transform-box: view-box; transform-origin: 20px 20px; }
  :global(.bot-ava[data-set='pixel'] .k-root) { transform-origin: 6px 6px; }
  :global(.bot-ava img.k-root) { transform-origin: 50% 50%; }
  :global(.bot-ava .fa-body), :global(.bot-ava .fa-eyes), :global(.bot-ava .fa-pupils) { transform-box: fill-box; transform-origin: 50% 50%; }
  :global(.bot-ava .fa-top), :global(.bot-ava .fa-ear-l), :global(.bot-ava .fa-ear-r) { transform-box: fill-box; transform-origin: 50% 100%; }
  :global(.bot-ava .k-eyes), :global(.bot-ava .k-pup), :global(.bot-ava .c-pan), :global(.bot-ava .c-arms), :global(.bot-ava .c-ph), :global(.bot-ava .e-spark) { transform-box: fill-box; transform-origin: 50% 50%; }
  :global(.bot-ava[data-set='cosmos'] .k-body), :global(.bot-ava .c-ring), :global(.bot-ava .c-passg), :global(.bot-ava .c-glow), :global(.bot-ava .c-spark), :global(.bot-ava .c-beams), :global(.bot-ava .c-disk) { transform-box: view-box; transform-origin: 20px 20px; }
  :global(.bot-ava .c-tail) { transform-box: view-box; transform-origin: 25px 15px; }
  :global(.bot-ava .c-flame), :global(.bot-ava .e-tent) { transform-box: fill-box; transform-origin: 50% 0%; }
  :global(.bot-ava .c-bands), :global(.bot-ava .c-craters), :global(.bot-ava .c-rocket) { transform-box: fill-box; }
  :global(.bot-ava .e-leaf) { transform-box: view-box; transform-origin: 21.2px 10.8px; }
  :global(.bot-ava .e-cap) { transform-box: view-box; transform-origin: 20px 23px; }
  :global(.bot-ava .e-bow) { transform-box: view-box; transform-origin: 20px 10.8px; }
  /* what shows only in a move: a satellite passing, a sprite's second frame and its lids, a star's spark */
  :global(.bot-ava .c-passg), :global(.bot-ava .p-a2), :global(.bot-ava .p-lids), :global(.bot-ava .e-spark) { opacity: 0; }

  /* small moves */
  :global(.bot-ava[data-anim='blink'] .fa-eyes), :global(.bot-ava[data-anim='blink'] .k-eyes) { animation: fa-blink .24s ease-in-out; }
  :global(.bot-ava[data-anim='blink2'] .fa-eyes), :global(.bot-ava[data-anim='blink2'] .k-eyes) { animation: fa-blink2 .58s ease-in-out; }
  :global(.bot-ava[data-anim='glance'] .fa-pupils), :global(.bot-ava[data-anim='glance'] .k-pup) { animation: fa-glance 1.3s ease-in-out; }
  :global(.bot-ava[data-set='pixel'][data-anim='blink'] .p-lids), :global(.bot-ava[data-set='pixel'][data-anim='blink2'] .p-lids) { animation: av-p-blink .31s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='glance'] .k-pup) { animation: av-p-glance 1.3s steps(1, end); }
  :global(.bot-ava[data-anim='pass'] .c-passg) { animation: av-pass 1.4s ease-in-out; }

  /* the tricks every avatar knows: the box jumps and squashes from its feet, `k-root` turns about the middle */
  :global(.bot-ava[data-anim='jump'] > svg), :global(.bot-ava[data-anim='jump'] > .pic) { animation: av-jump 1.1s; }
  :global(.bot-ava[data-anim='flip'] > svg), :global(.bot-ava[data-anim='flip'] > .pic) { animation: av-flip 1.3s; }
  :global(.bot-ava[data-anim='flip'] .k-root) { animation: av-turn 1.3s ease-in-out; }
  :global(.bot-ava[data-anim='roll'] > svg), :global(.bot-ava[data-anim='roll'] > .pic) { animation: av-roll 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='roll'] .k-root) { animation: av-roll-r 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='dance'] > svg), :global(.bot-ava[data-anim='dance'] > .pic) { animation: av-dance 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='dance'] .k-root) { animation: av-dance-r 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='peek'] > svg), :global(.bot-ava[data-anim='peek'] > .pic) { animation: av-peek 1.2s ease-in-out; }
  :global(.bot-ava[data-anim='stretch'] > svg), :global(.bot-ava[data-anim='stretch'] > .pic) { animation: av-stretch 1.2s ease-in-out; }
  /* a sprite does them frame by frame, in whole pixels and quarter turns (it has no stretch) */
  :global(.bot-ava[data-set='pixel'][data-anim='jump'] > svg) { animation: av-p-jump 1.1s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='flip'] > svg) { animation: av-p-jump 1.3s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='flip'] .k-root) { animation: av-p-turn 1.3s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='roll'] > svg) { animation: av-p-roll 1.6s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='roll'] .k-root) { animation: av-p-roll-r 1.6s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='dance'] > svg) { animation: av-p-dance 1.4s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='dance'] .k-root) { animation: none; }
  :global(.bot-ava[data-set='pixel'][data-anim='peek'] > svg) { animation: av-p-peek 1.2s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='dance'] .p-a1), :global(.bot-ava[data-set='pixel'][data-anim='peek'] .p-a1) { animation: av-p-flick 1.4s steps(1, end); }
  :global(.bot-ava[data-set='pixel'][data-anim='dance'] .p-a2), :global(.bot-ava[data-set='pixel'][data-anim='peek'] .p-a2) { animation: av-p-flick-b 1.4s steps(1, end); }

  /* `own` — a character's own trick. A tile: its former small move (an antenna, an ear, a tilt …) and a move of the whole
     face with it (a hop, a nod, a shake of the head, a squint, a ghost's rise) — a trick like any other (avatarLife.ts
     trickOf); "Animals" have theirs in faces/beast.css */
  :global(.bot-ava[data-anim='own'][data-look='pilot'] .fa-top) { animation: fa-wiggle 1s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='owl'] .fa-body) { animation: fa-tilt 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='cat'] .fa-ear-r) { animation: fa-twitch .55s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='eye'] .fa-pupils) { animation: fa-look 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='visor'] .fa-pupils) { animation: fa-scan 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='bear'] .fa-ear-l) { animation: fa-twitch .55s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='bear'] .fa-ear-r) { animation: fa-twitch .55s ease-in-out .28s; }
  :global(.bot-ava[data-anim='own'][data-look='fox'] .fa-ear-l) { animation: fa-twitch .55s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='ghost'] .fa-body) { animation: fa-float 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='pilot'] > svg), :global(.bot-ava[data-anim='own'][data-look='visor'] > svg), :global(.bot-ava[data-anim='own'][data-look='fox'] > svg) { animation: av-hopsmall 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='owl'] > svg) { animation: av-nod 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='cat'] .fa-body) { animation: av-headshake 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='eye'] > svg) { animation: av-squint 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='bear'] .fa-body) { animation: av-nod 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='fox'] .fa-body) { animation: fa-tilt 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='ghost'] > svg) { animation: av-ghost 1.6s ease-in-out; }
  /* an owner's picture has no parts: it takes a breath */
  :global(.bot-ava[data-anim='own'] img) { animation: fa-breath 1.2s ease-in-out; }
  /* a celestial body moves inside its round sky; the sky itself may hop */
  :global(.bot-ava[data-anim='own'][data-look='saturn'] > svg), :global(.bot-ava[data-anim='own'][data-look='giant'] > svg), :global(.bot-ava[data-anim='own'][data-look='moon'] > svg), :global(.bot-ava[data-anim='own'][data-look='galaxy'] > svg) { animation: av-hopsmall 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='saturn'] .c-ring) { animation: av-rev 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='giant'] .c-bands) { animation: av-bands 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='moon'] .c-craters) { animation: av-craters 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='pulsar'] > svg) { animation: av-hopsmall 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='pulsar'] .c-glow), :global(.bot-ava[data-anim='own'][data-look='pulsar'] .c-spark) { animation: av-dflash 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='pulsar'] .c-beams) { animation: av-half 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='galaxy'] .c-arms) { animation: av-rev 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='comet'] .k-body) { animation: av-comet 1.5s; }
  :global(.bot-ava[data-anim='own'][data-look='hole'] > svg) { animation: av-gulp 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='hole'] .k-body) { animation: av-suck 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='hole'] .c-disk) { animation: av-rev 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='rocket'] .c-rocket) { animation: av-launch 1.6s; }
  :global(.bot-ava[data-anim='own'][data-look='rocket'] .c-flame) { animation: av-burn .4s ease-in-out 4; }
  :global(.bot-ava[data-anim='own'][data-look='probe'] .k-body) { animation: av-orbit 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='probe'] .c-pan) { animation: av-glint 1.6s ease-in-out; }
  /* a sprite, frame by frame */
  :global(.bot-ava[data-anim='own'][data-look='pxrobot'] > svg), :global(.bot-ava[data-anim='own'][data-look='pxcat'] > svg) { animation: av-p-jump 1.2s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxrobot'] .p-a1), :global(.bot-ava[data-anim='own'][data-look='pxcat'] .p-a1), :global(.bot-ava[data-anim='own'][data-look='pxbat'] .p-a1), :global(.bot-ava[data-anim='own'][data-look='pxbee'] .p-a1), :global(.bot-ava[data-anim='own'][data-look='pxalien'] .p-a1) { animation: av-p-flick .4s steps(1, end) 4; }
  :global(.bot-ava[data-anim='own'][data-look='pxrobot'] .p-a2), :global(.bot-ava[data-anim='own'][data-look='pxcat'] .p-a2), :global(.bot-ava[data-anim='own'][data-look='pxbat'] .p-a2), :global(.bot-ava[data-anim='own'][data-look='pxbee'] .p-a2), :global(.bot-ava[data-anim='own'][data-look='pxalien'] .p-a2) { animation: av-p-flick-b .4s steps(1, end) 4; }
  :global(.bot-ava[data-anim='own'][data-look='pxowl'] > svg), :global(.bot-ava[data-anim='own'][data-look='pxknight'] > svg) { animation: av-p-hop2 1.4s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxowl'] .k-root) { animation: av-p-tilt 1.4s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxknight'] .k-root) { animation: av-p-spin4 1.4s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxghost'] > svg) { animation: av-p-rise 1.6s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxghost'] .k-root) { animation: av-p-upside 1.6s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxalien'] > svg) { animation: av-p-sidestep 1.6s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxpenguin'] > svg) { animation: av-p-waddle 1.6s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxpenguin'] .k-root) { animation: av-p-belly 1.6s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxpenguin'] .p-a1) { animation: av-p-flick .32s steps(1, end) 2; }
  :global(.bot-ava[data-anim='own'][data-look='pxpenguin'] .p-a2) { animation: av-p-flick-b .32s steps(1, end) 2; }
  :global(.bot-ava[data-anim='own'][data-look='pxbat'] > svg) { animation: av-p-dive 1.5s steps(1, end); }
  :global(.bot-ava[data-anim='own'][data-look='pxbee'] > svg) { animation: av-p-zigzag 1.5s steps(1, end); }
  /* a soft creature */
  :global(.bot-ava[data-anim='own'][data-look='star'] > svg) { animation: av-jump 1.4s; }
  :global(.bot-ava[data-anim='own'][data-look='star'] .k-root) { animation: av-turn 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='star'] .e-spark) { animation: av-spark 1.4s ease-out; }
  :global(.bot-ava[data-anim='own'][data-look='bean'] > svg) { animation: av-roll 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='bean'] .k-root) { animation: av-roll-r 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='cloud'] > svg) { animation: av-float 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='cloud'] .k-root) { animation: av-puff 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='flame'] > svg) { animation: av-tongue 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='drop'] > svg) { animation: av-drip 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='sprout'] > svg) { animation: av-latejump 1.4s; }
  :global(.bot-ava[data-anim='own'][data-look='sprout'] .e-leaf) { animation: av-wave 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='shroom'] > svg) { animation: av-latejump 1.5s; }
  :global(.bot-ava[data-anim='own'][data-look='shroom'] .e-cap) { animation: av-capspring 1.5s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='jelly'] > svg) { animation: av-stroke 1.6s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='jelly'] .e-tent) { animation: av-tent .8s ease-in-out 2; }
  :global(.bot-ava[data-anim='own'][data-look='parcel'] > svg) { animation: av-shake 1.4s ease-in-out; }
  :global(.bot-ava[data-anim='own'][data-look='parcel'] .e-bow) { animation: av-lid 1.4s ease-in-out; }
  /* a system that asks for less motion stops them, unless the owner said "always" for the avatars ("Settings → Appearance",
     prefs.svelte.ts puts `data-motion` on the root); "off" needs no rule: nothing moves by itself then (avatarLife.ts), and a
     trick asked for — a pick in the form — plays; under this rule it is not put on at all (avatarLife.ts `reduced`) */
  @media (prefers-reduced-motion: reduce) { :global(:root:not([data-motion='always']) .bot-ava[data-anim] *) { animation: none !important; } }

  /* the keyframes of the small moves */
  @keyframes -global-fa-blink { 0%, 100% { transform: scaleY(1); } 40%, 60% { transform: scaleY(.1); } }
  @keyframes -global-fa-blink2 { 0%, 38%, 62%, 100% { transform: scaleY(1); } 14%, 24% { transform: scaleY(.1); } 76%, 86% { transform: scaleY(.1); } }
  @keyframes -global-fa-glance { 0%, 100% { transform: translateX(0); } 22%, 72% { transform: translateX(calc(var(--fa-side, 1) * 1.1px)); } }
  @keyframes -global-fa-look { 0%, 100% { transform: translate(0, 0); } 18%, 38% { transform: translate(calc(var(--fa-side, 1) * 1.3px), 0); } 56%, 78% { transform: translate(calc(var(--fa-side, 1) * -1.3px), 0); } }
  @keyframes -global-fa-scan { 0%, 100% { transform: translateX(0); } 25% { transform: translateX(2.6px); } 50% { transform: translateX(0); } 75% { transform: translateX(-2.6px); } }
  @keyframes -global-fa-wiggle { 0%, 100% { transform: rotate(0); } 20% { transform: rotate(14deg); } 45% { transform: rotate(-11deg); } 70% { transform: rotate(6deg); } }
  @keyframes -global-fa-twitch { 0%, 100% { transform: rotate(0); } 30% { transform: rotate(calc(var(--fa-side, 1) * 13deg)); } 60% { transform: rotate(calc(var(--fa-side, 1) * -5deg)); } }
  @keyframes -global-fa-tilt { 0%, 100% { transform: rotate(0); } 25%, 70% { transform: rotate(calc(var(--fa-side, 1) * 7deg)); } }
  @keyframes -global-fa-float { 0%, 100% { transform: translateY(0); } 50% { transform: translateY(-1.6px); } }
  @keyframes -global-fa-breath { 0%, 100% { transform: scale(1); } 50% { transform: scale(1.05); } }
  @keyframes -global-av-p-blink { 0% { opacity: 0; } 12% { opacity: 1; } 88% { opacity: 0; } }
  @keyframes -global-av-p-glance { 0% { transform: translateX(0); } 14% { transform: translateX(calc(var(--fa-side, 1) * 1px)); } 80% { transform: translateX(0); } }
  @keyframes -global-av-pass { 0% { transform: rotate(-70deg); opacity: 0; } 15%, 85% { opacity: 1; } 100% { transform: rotate(70deg); opacity: 0; } }

  /* the keyframes of the tricks: a wind-up, the action, the landing */
  @keyframes -global-av-jump {
    0% { transform: none; animation-timing-function: ease-out; }
    16% { transform: scale(1.2, .8); animation-timing-function: cubic-bezier(.2, .7, .4, 1); }
    46% { transform: translateY(calc(var(--tamp, 1) * -48%)) scale(.9, 1.12); animation-timing-function: ease-in-out; }
    56% { transform: translateY(calc(var(--tamp, 1) * -52%)) scale(.96, 1.04); animation-timing-function: cubic-bezier(.5, 0, .9, .5); }
    76% { transform: translateY(0) scale(1.22, .78); animation-timing-function: ease-out; }
    88% { transform: scale(.95, 1.05); }
    100% { transform: none; }
  }
  @keyframes -global-av-flip {
    0% { transform: none; animation-timing-function: ease-out; }
    14% { transform: scale(1.22, .78); animation-timing-function: cubic-bezier(.2, .7, .4, 1); }
    44% { transform: translateY(calc(var(--tamp, 1) * -62%)) scale(.94, 1.06); animation-timing-function: cubic-bezier(.5, 0, .9, .5); }
    74% { transform: translateY(0) scale(1.24, .76); animation-timing-function: ease-out; }
    86% { transform: scale(.95, 1.05); }
    100% { transform: none; }
  }
  @keyframes -global-av-turn { 0%, 18% { transform: rotate(0); } 70%, 100% { transform: rotate(calc(var(--fa-side, 1) * 360deg)); } }
  @keyframes -global-av-roll { 0% { transform: none; } 10% { transform: scale(1.18, .82); } 28% { transform: translate(calc(var(--tamp, 1) * -25%), calc(var(--tamp, 1) * -40%)); } 46% { transform: translate(calc(var(--tamp, 1) * -25%), 0) scale(1.15, .85); } 56% { transform: translate(calc(var(--tamp, 1) * -25%), 0); } 74% { transform: translate(calc(var(--tamp, 1) * -10%), calc(var(--tamp, 1) * -36%)); } 88% { transform: translate(0, 0) scale(1.18, .82); } 95% { transform: scale(.97, 1.03); } 100% { transform: none; } }
  @keyframes -global-av-roll-r { 0%, 10% { transform: rotate(0); } 46%, 56% { transform: rotate(-360deg); } 88%, 100% { transform: rotate(0); } }
  @keyframes -global-av-dance { 0%, 100% { transform: none; } 12%, 62% { transform: translate(-16%, -18%); } 25%, 50%, 75% { transform: scale(1.14, .86); } 37%, 87% { transform: translate(16%, -18%); } }
  @keyframes -global-av-dance-r { 0%, 25%, 50%, 75%, 100% { transform: rotate(0); } 12%, 62% { transform: rotate(-20deg); } 37%, 87% { transform: rotate(20deg); } }
  @keyframes -global-av-peek { 0% { transform: none; } 14% { transform: scale(1.18, .82); } 34%, 48% { transform: scale(1.12, .06); opacity: .5; } 66% { transform: translateY(calc(var(--tamp, 1) * -34%)) scale(.84, 1.24); opacity: 1; } 84% { transform: translateY(0) scale(1.18, .82); } 93% { transform: scale(.97, 1.03); } 100% { transform: none; } }
  @keyframes -global-av-stretch { 0%, 100% { transform: none; } 14% { transform: scale(1.14, .86); } 40%, 58% { transform: scale(.8, 1.36); } 78% { transform: scale(1.2, .82); } 90% { transform: scale(.97, 1.03); } }
  @keyframes -global-av-spark { 0%, 38% { opacity: 0; transform: scale(.2) rotate(0); } 56% { opacity: 1; transform: scale(1.6) rotate(45deg); } 80%, 100% { opacity: 0; transform: scale(.4) rotate(90deg); } }
  @keyframes -global-av-float { 0% { transform: none; } 14% { transform: scale(1.14, .86); } 36% { transform: translate(-24%, -24%); } 64% { transform: translate(24%, -24%); } 86% { transform: translate(0, 0) scale(1.14, .86); } 100% { transform: none; } }
  @keyframes -global-av-puff { 0%, 14%, 92%, 100% { transform: scale(1); } 30%, 74% { transform: scale(1.24); } }
  @keyframes -global-av-tongue { 0% { transform: none; } 14% { transform: scale(1.16, .84); } 32% { transform: scale(.7, 1.5); } 54% { transform: translateY(calc(var(--tamp, 1) * -46%)) scale(.9, 1.14); } 76% { transform: translateY(0) scale(1.22, .78); } 88% { transform: scale(.96, 1.04); } 100% { transform: none; } }
  @keyframes -global-av-drip { 0% { transform: none; } 22% { transform: translateY(16%) scale(.8, 1.34); } 34% { transform: translateY(16%) scale(1.3, .7); } 58% { transform: translateY(calc(var(--tamp, 1) * -50%)) scale(.9, 1.12); } 80% { transform: translateY(0) scale(1.22, .78); } 91% { transform: scale(.96, 1.04); } 100% { transform: none; } }
  @keyframes -global-av-latejump {
    0%, 46% { transform: none; animation-timing-function: ease-out; }
    56% { transform: scale(1.2, .8); animation-timing-function: cubic-bezier(.2, .7, .4, 1); }
    72% { transform: translateY(calc(var(--tamp, 1) * -42%)) scale(.92, 1.1); animation-timing-function: cubic-bezier(.5, 0, .9, .5); }
    88% { transform: translateY(0) scale(1.2, .8); animation-timing-function: ease-out; }
    95% { transform: scale(.97, 1.03); }
    100% { transform: none; }
  }
  @keyframes -global-av-wave { 0%, 60%, 100% { transform: rotate(0); } 12%, 36% { transform: rotate(-38deg); } 24%, 48% { transform: rotate(32deg); } }
  @keyframes -global-av-capspring { 0%, 48%, 100% { transform: none; } 12% { transform: scale(1.2, .68); } 26% { transform: translateY(-3px) scale(.9, 1.24); } 38% { transform: scale(1.06, .92); } }
  @keyframes -global-av-stroke { 0% { transform: none; } 12% { transform: scale(1.24, .78); } 28% { transform: translateY(calc(var(--tamp, 1) * -30%)) scale(.84, 1.2); } 40% { transform: translateY(calc(var(--tamp, 1) * -32%)) scale(1.18, .84); } 54% { transform: translateY(calc(var(--tamp, 1) * -52%)) scale(.88, 1.14); } 64% { transform: translateY(calc(var(--tamp, 1) * -52%)); } 100% { transform: none; } }
  @keyframes -global-av-tent { 0%, 100% { transform: skewX(0); } 25% { transform: skewX(8deg); } 60% { transform: skewX(-7deg); } }
  @keyframes -global-av-lid { 0%, 64%, 100% { transform: none; } 10% { transform: translateY(1px); } 34% { transform: translateY(-15px) rotate(-25deg); } 52% { transform: none; } 58% { transform: translateY(-3px); } }
  @keyframes -global-av-shake { 0%, 22%, 50%, 94%, 100% { transform: none; } 10% { transform: scale(1.12, .88); } 56% { transform: scale(1.12, .88); } 62% { transform: translateX(-8%) rotate(-7deg); } 70% { transform: translateX(8%) rotate(7deg); } 78% { transform: translateX(-6%) rotate(-4deg); } 86% { transform: translateX(4%) rotate(2deg); } }
  @keyframes -global-av-hopsmall { 0% { transform: none; } 12% { transform: scale(1.12, .88); } 40% { transform: translateY(calc(var(--tamp, 1) * -26%)); } 64% { transform: translateY(0) scale(1.14, .86); } 78% { transform: scale(.97, 1.03); } 100% { transform: none; } }
  /* a tile's whole face: an owl's and a bear's nod, a cat's shake of the head, an eye's squint, a ghost's rise */
  @keyframes -global-av-nod { 0%, 100% { transform: none; } 20%, 50% { transform: translateY(5%); } 35%, 65% { transform: translateY(-3%); } }
  @keyframes -global-av-headshake { 0%, 100% { transform: rotate(0); } 20% { transform: rotate(-9deg); } 40% { transform: rotate(8deg); } 60% { transform: rotate(-6deg); } 80% { transform: rotate(3deg); } }
  @keyframes -global-av-squint { 0%, 100% { transform: none; } 12% { transform: scaleY(.18); } 24% { transform: none; } }
  @keyframes -global-av-ghost { 0%, 100% { transform: none; opacity: 1; } 40% { transform: translateY(calc(var(--tamp, 1) * -30%)); opacity: .45; } 70% { transform: translateY(calc(var(--tamp, 1) * -12%)); opacity: .8; } }
  @keyframes -global-av-rev { 0%, 12% { transform: rotate(0); } 80%, 100% { transform: rotate(calc(var(--fa-side, 1) * 360deg)); } }
  @keyframes -global-av-half { 0%, 10% { transform: rotate(0); } 85%, 100% { transform: rotate(180deg); } }
  @keyframes -global-av-bands { 0%, 10% { transform: translateX(0); } 85%, 100% { transform: translateX(-26px); } }
  @keyframes -global-av-craters { 0%, 10% { transform: translateX(0); } 85%, 100% { transform: translateX(24px); } }
  @keyframes -global-av-dflash { 0%, 50%, 100% { transform: scale(1); } 22%, 72% { transform: scale(1.7); } }
  @keyframes -global-av-comet {
    0% { transform: none; }
    12% { transform: translate(-2px, 2px); animation-timing-function: cubic-bezier(.5, 0, .9, .4); }
    40% { transform: translate(18px, -18px); animation-timing-function: step-end; }
    41% { transform: translate(-22px, 22px); animation-timing-function: cubic-bezier(.1, .6, .3, 1); }
    82% { transform: translate(1px, -1px); }
    100% { transform: none; }
  }
  @keyframes -global-av-suck { 0%, 100% { transform: none; } 18% { transform: scale(1.08); } 46%, 60% { transform: scale(.45) rotate(-200deg); } 80% { transform: scale(1.14) rotate(-360deg); } 92% { transform: scale(.97) rotate(-360deg); } }
  @keyframes -global-av-gulp { 0%, 100% { transform: none; } 46%, 60% { transform: scale(.86, .86); } 80% { transform: scale(1.1, .92); } 92% { transform: scale(.97, 1.03); } }
  @keyframes -global-av-launch {
    0% { transform: none; }
    6%, 18% { transform: translateX(-1px); }
    12%, 24% { transform: translateX(1px); }
    30% { transform: translateY(2px); animation-timing-function: cubic-bezier(.6, 0, .9, .4); }
    52% { transform: translateY(-36px); animation-timing-function: step-end; }
    53% { transform: translateY(36px); animation-timing-function: cubic-bezier(.1, .6, .3, 1); }
    86% { transform: translateY(-1.5px); }
    100% { transform: none; }
  }
  @keyframes -global-av-burn { 0%, 100% { transform: scaleY(1); } 20% { transform: scaleY(1.3); } 40% { transform: scaleY(.85); } 60% { transform: scaleY(1.25); } 80% { transform: scaleY(.9); } }
  @keyframes -global-av-orbit {
    0%, 100% { transform: rotate(0) translateY(0) rotate(0) scale(1); }
    15% { transform: rotate(0) translateY(-9px) rotate(0) scale(.62); }
    33% { transform: rotate(120deg) translateY(-9px) rotate(-120deg) scale(.62); }
    51% { transform: rotate(240deg) translateY(-9px) rotate(-240deg) scale(.62); }
    69% { transform: rotate(360deg) translateY(-9px) rotate(-360deg) scale(.62); }
    86% { transform: rotate(360deg) translateY(0) rotate(-360deg) scale(1); }
  }
  @keyframes -global-av-glint { 0%, 70%, 100% { opacity: 1; } 78% { opacity: .35; } 86% { opacity: 1; } 92% { opacity: .5; } }
  /* a sprite's: whole pixels of its box (1 px = 8.333 %) and quarter turns */
  @keyframes -global-av-p-jump { 0% { transform: none; } 12% { transform: translateY(8.333%); } 24% { transform: translateY(-16.667%); } 36% { transform: translateY(-25%); } 60% { transform: translateY(-16.667%); } 72% { transform: translateY(0); } 80% { transform: translateY(8.333%); } 90% { transform: none; } }
  @keyframes -global-av-p-hop2 { 0% { transform: none; } 8% { transform: translateY(8.333%); } 16% { transform: translateY(-16.667%); } 84% { transform: translateY(-16.667%); } 92% { transform: translateY(8.333%); } 100% { transform: none; } }
  @keyframes -global-av-p-turn { 0%, 24% { transform: none; } 36% { transform: rotate(calc(var(--fa-side, 1) * 90deg)); } 48% { transform: rotate(calc(var(--fa-side, 1) * 180deg)); } 60% { transform: rotate(calc(var(--fa-side, 1) * 270deg)); } 72%, 100% { transform: none; } }
  @keyframes -global-av-p-roll { 0% { transform: none; } 8% { transform: translateY(8.333%); } 18% { transform: translate(-8.333%, -8.333%); } 28% { transform: translate(-16.667%, -16.667%); } 38% { transform: translate(-25%, -8.333%); } 48% { transform: translate(-25%, 0); } 58% { transform: translate(-16.667%, -8.333%); } 70% { transform: translate(-8.333%, -16.667%); } 82% { transform: translate(0, -8.333%); } 90% { transform: translateY(8.333%); } 96% { transform: none; } }
  @keyframes -global-av-p-roll-r { 0%, 8% { transform: none; } 18% { transform: rotate(-90deg); } 28% { transform: rotate(-180deg); } 38% { transform: rotate(-270deg); } 48% { transform: none; } 58% { transform: rotate(90deg); } 70% { transform: rotate(180deg); } 82% { transform: rotate(270deg); } 90%, 100% { transform: none; } }
  @keyframes -global-av-p-dance { 0%, 25%, 50%, 75%, 100% { transform: none; } 12%, 62% { transform: translate(-25%, -8.333%); } 37%, 87% { transform: translate(25%, -8.333%); } }
  @keyframes -global-av-p-peek { 0% { transform: none; } 10% { transform: translateY(8.333%); } 20% { transform: translateY(16.667%); opacity: .6; } 30% { transform: translateY(25%); opacity: .25; } 40%, 52% { transform: translateY(33.333%); opacity: 0; } 60% { transform: translateY(-25%); opacity: 1; } 72% { transform: translateY(-16.667%); } 82% { transform: translateY(0); } 90% { transform: translateY(8.333%); } 100% { transform: none; } }
  @keyframes -global-av-p-flick { 0%, 50% { opacity: 1; } 25%, 75% { opacity: 0; } }
  @keyframes -global-av-p-flick-b { 0%, 50% { opacity: 0; } 25%, 75% { opacity: 1; } }
  @keyframes -global-av-p-tilt { 0%, 16%, 48%, 84%, 100% { transform: none; } 24%, 40% { transform: rotate(90deg); } 56%, 76% { transform: rotate(-90deg); } }
  @keyframes -global-av-p-rise { 0% { transform: none; } 8% { transform: translateY(8.333%); } 14% { transform: translateY(-8.333%); } 20% { transform: translateY(-16.667%); } 26% { transform: translateY(-25%); } 32%, 72% { transform: translateY(-33.333%); } 80% { transform: translateY(-25%); } 86% { transform: translateY(-16.667%); } 92% { transform: translateY(-8.333%); } 100% { transform: none; } }
  @keyframes -global-av-p-upside { 0%, 32% { transform: none; } 40% { transform: rotate(90deg); } 48%, 58% { transform: rotate(180deg); } 66% { transform: rotate(270deg); } 72%, 100% { transform: none; } }
  @keyframes -global-av-p-sidestep { 0% { transform: none; } 10% { transform: translate(-8.333%, -8.333%); } 20% { transform: translateX(-16.667%); } 30% { transform: translate(-25%, -8.333%); } 40% { transform: translateX(-25%); } 50% { transform: translate(-8.333%, -8.333%); } 60% { transform: translateX(8.333%); } 70% { transform: translate(25%, -8.333%); } 80% { transform: translateX(25%); } 90% { transform: translate(8.333%, -8.333%); } 100% { transform: none; } }
  @keyframes -global-av-p-waddle { 0% { transform: none; } 10%, 30% { transform: translateX(-8.333%); } 20%, 40% { transform: translateX(8.333%); } 46% { transform: translateY(8.333%); } 54% { transform: translate(8.333%, 8.333%); } 62% { transform: translate(16.667%, 8.333%); } 70%, 78% { transform: translate(25%, 8.333%); } 86% { transform: translate(16.667%, 8.333%); } 92% { transform: translate(8.333%, 0); } 100% { transform: none; } }
  @keyframes -global-av-p-belly { 0%, 46%, 92%, 100% { transform: none; } 54%, 86% { transform: rotate(90deg); } }
  @keyframes -global-av-p-spin4 { 0%, 12%, 88%, 100% { transform: none; } 30% { transform: rotate(90deg); } 48% { transform: rotate(180deg); } 66% { transform: rotate(270deg); } }
  @keyframes -global-av-p-dive { 0% { transform: none; } 12% { transform: translateY(-8.333%); } 24% { transform: translateY(-16.667%); } 36% { transform: translateY(-25%); } 46% { transform: translateY(0); } 54% { transform: translateY(16.667%); } 64% { transform: translateY(8.333%); } 74% { transform: translateY(-8.333%); } 86% { transform: none; } }
  @keyframes -global-av-p-zigzag { 0% { transform: none; } 10% { transform: translate(8.333%, -8.333%); } 20% { transform: translate(-8.333%, -16.667%); } 30% { transform: translate(16.667%, -25%); } 40% { transform: translate(-16.667%, -33.333%); } 50% { transform: translate(16.667%, -25%); } 60% { transform: translate(-8.333%, -16.667%); } 70% { transform: translate(8.333%, -8.333%); } 80% { transform: translate(-8.333%, 0); } 90%, 100% { transform: none; } }
</style>
