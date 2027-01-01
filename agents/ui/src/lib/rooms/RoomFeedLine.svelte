<!-- One line of a room's feed: the owner's message, a bot's answer, a note. An answer is pressed to see "What the bot read and did"; the same and "Copy" stand in
     its menu — "⋯" beside the time, the right button, a long press. A press on a link, on a button of the text, one that ends a selection, or a double click that
     takes a word is not a press on the answer. A note in place of an answer that was to come looks like what it is, and he can be asked once more by it. What the
     clock has sent, a new beginning and files have components of their own: RoomRun, RunMark, RoomAnew, FileChips. -->
<script lang="ts">
  import BotAvatar from '../BotAvatar.svelte';
  import FileChips from '../FileChips.svelte';
  import Icon from '../Icon.svelte';
  import Md from '../Md.svelte';
  import { fmt, t } from '../i18n';
  import { menu } from '../menu.svelte';
  import { toast } from '../toast.svelte';
  import { ui } from '../state.svelte';
  import { roomFile, type AnswerLine, type NoteLine, type RoomLine } from '../roomsLite';
  import RoomAnew from './RoomAnew.svelte';
  import RoomRun from './RoomRun.svelte';
  import RunMark from './RunMark.svelte';
  import { copyText } from './copy';
  import { wsLinks } from './files';
  import type { OpenRoom } from './open.svelte';
  import { noteWords } from './say';
  let { l, r, onface, ontrace, onjob, onagain }: { l: RoomLine; r: OpenRoom; onface: (bot: string) => void; ontrace: (bot: string, line: AnswerLine | null) => void; onjob: (id: number) => void; onagain: (l: NoteLine) => void } = $props();
  const bot = $derived(l.bot ? r.bot(l.bot) : null), leads = $derived(!!l.bot && r.shown?.lead === l.bot && !bot?.gone);
  const more = $derived(l.kind === 'answer' ? r.more(l) : 0);
  const time = $derived(new Date(l.at * 1000)), name = (id: string) => r.bot(id).name;
  /** the bot can be asked: he is in the room, and there is a field to write in */
  const here = $derived(!!l.bot && !!r.shown?.bots.includes(l.bot) && !r.shown.problem);
  const free = () => getSelection()?.isCollapsed ?? true;
  /** it stands above the last new beginning: the chat it was said in is gone, and there is nothing to open */
  const former = $derived(l.n < r.anew);
  /** (under a mouse a second click may come, for a word: it is waited for) */
  let waits: ReturnType<typeof setTimeout> | undefined; $effect(() => () => clearTimeout(waits));
  function press(e: MouseEvent, a: AnswerLine) {
    clearTimeout(waits); if (former || e.detail > 1 || (e.target as HTMLElement).closest('a, button, summary, input, select, video, audio, [role="button"]') || !free()) return;
    if (((e as PointerEvent).pointerType || (ui.coarse ? 'touch' : 'mouse')) !== 'mouse') return ontrace(a.bot, a); waits = setTimeout(() => { if (free()) ontrace(a.bot, a); }, 280);
  }
  const whole = (a: AnswerLine) => [a.text, ...a.asks.map((x) => `→ ${name(x.to)}: ${x.text}`)].filter(Boolean).join('\n\n');
  function show(el: HTMLElement, a: AnswerLine) {
    menu.show(el, [...(former ? [] : [{ icon: 'eye', label: t('rm.trace'), on: () => ontrace(a.bot, a) }]), { icon: 'copy', label: t('md.copy'), on: () => void copyText(whole(a)).then(() => toast(t('md.copied'))) }]);
  }
  /** (a long press of a finger, the right button: the menu stands where the hand is) */
  let spot = $state<HTMLElement | null>(null), at = $state({ x: 0, y: 0 });
  function context(e: MouseEvent, a: AnswerLine) {
    if ((e.target as HTMLElement).closest('a, img') || !free()) return; e.preventDefault(); const box = (e.currentTarget as HTMLElement).getBoundingClientRect(); at = { x: e.clientX - box.left, y: e.clientY - box.top }; requestAnimationFrame(() => { if (spot) show(spot, a); });
  }
</script>

<!-- (a service put back to one from before says nothing of the files of an answer or a note) -->
{#snippet files()}{#if l.files?.length}<FileChips files={l.files} href={(f) => roomFile(r.id, f.file)} />{/if}{/snippet}

{#if l.kind === 'job' || (l.kind === 'owner' && l.quiet) || (l.kind === 'note' && l.code === 'job')}<RoomRun {l} {r} {onjob} />
{:else if l.kind === 'owner'}
  <div class="rl-me" class:job={!!l.job} data-n={l.n} data-rid={l.rid}>{@render files()}{l.text}{#if l.job}<RunMark job={l.job} {onjob} />{:else if l.all}<small>{t('rm.toAll')}</small>{/if}</div>
{:else if l.kind === 'answer'}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions (the keyboard has "⋯" for the same) -->
  <article class="rl" data-n={l.n} data-bot={l.bot} aria-label={bot?.name} oncontextmenu={(e) => context(e, l)}>
    {#if here}<button class="ghost rl-face" title={t('rm.m.askBot', { bot: bot!.name })} aria-label={t('rm.m.askBot', { bot: bot!.name })} onclick={() => onface(l.bot)}><BotAvatar avatar={bot!.avatar} size={28} compact /></button>{:else}<span class="rl-face"><BotAvatar avatar={bot?.avatar} size={28} compact /></span>{/if}
    <div class="rl-body">
      <div class="rl-who"><b>{bot?.name}</b>{#if leads}<i>· {t('rm.lead')}</i>{/if}{#if l.late}<i data-late>· {t('rm.late')}</i>{/if}<time datetime={time.toISOString()}>{fmt.time(time)}</time></div>
      {#each l.for as f, i (i)}<div class="rl-for" title={f.text}>↳ {f.by === 'owner' ? t('rm.you') : name(f.by)}: {f.text}</div>{/each}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (the keyboard has "⋯" for the same) -->
      {#if l.text}<div class="rl-text" class:former onclick={(e) => press(e, l)} use:wsLinks={{ ws: r.shown?.workspace ?? '', dir: bot?.dir ?? '' }}><Md text={l.text} /></div>{/if}
      {@render files()}
      {#each l.asks as a, i (i)}<div class="rl-ask">→ <b>{name(a.to)}:</b> {a.text}</div>{/each}
      {#if l.cut}<button class="link rl-more" data-cut onclick={() => ontrace(l.bot, l)}>{t('rm.cut')}</button>{/if}
      {#if more}<button class="link rl-more" data-more onclick={() => ontrace(l.bot, former ? l : null)}>{t('rm.more', { n: more })}</button>{/if}
    </div>
    <button class="ghost icon xs rl-menu" aria-label={t('sec.more')} title={t('sec.more')} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); show(e.currentTarget as HTMLElement, l); }}><Icon name="more" size="s" /></button>
    <i class="rl-spot" bind:this={spot} style="left: {at.x}px; top: {at.y}px" aria-hidden="true" title={t('sec.more')}></i>
  </article>
{:else if l.code === 'anew'}<RoomAnew {l} />
{:else}
  <div class="rl-note" class:whole={!l.bot} class:bad={l.code === 'no_answer'} data-n={l.n} data-note={l.code} data-bot={l.bot || undefined}>{#if l.code === 'no_answer'}<Icon name="alert" size="s" />{/if}<span>{noteWords(l, bot?.name ?? '', l.lead ? name(l.lead) : '')}</span>{#if l.code === 'no_answer' && l.why === 'adapter'}{' '}<button class="link" onclick={() => { ui.popen = false; ui.section = 'work'; }}>{t('sec.work')}</button>{:else if r.unanswered(l) !== null}{' '}<button class="link" data-again={l.bot} onclick={() => onagain(l as NoteLine)}>{t('rm.again')}</button>{/if}</div>
  {@render files()}
{/if}
