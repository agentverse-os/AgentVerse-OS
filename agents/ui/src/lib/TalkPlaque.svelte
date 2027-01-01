<!-- A conversation by voice goes on and its strip is not in sight (talk.svelte.ts `look`): a bar over the app — the microphone is never
     on without a sign of it. A press goes back to the chat, to a bot's where the bot is. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { talk } from './talk.svelte';
  import { clock } from './talks';
  import { data, ui } from './state.svelte';
  import { openIds } from './botThreads';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import TalkBars from './TalkBars.svelte';
  import './talk.css';
  // (the frame gives the bar its place: talk.css)
  onMount(() => { const root = document.documentElement; root.setAttribute('data-talk-bar', ''); return () => root.removeAttribute('data-talk-bar'); });
  let now = $state(Date.now());
  $effect(() => { const i = setInterval(() => (now = Date.now()), 500); return () => clearInterval(i); });
  const s = $derived(data.project(talk.ws)?.sessions?.find((x) => x.id === talk.session));
  const bot = $derived(data.bots.find((b) => b.workspace === talk.ws && openIds(b).has(talk.session)));
  const title = $derived(bot?.name || s?.label || s?.title || talk.ws);
  const waits = $derived(talk.agent === 'waiting');
  // (what goes well needs no word of its own: the name says it; anything else is told)
  const calm = $derived(talk.phase === 'live' && !talk.lost && !waits && !talk.muted && !talk.taken && !talk.deaf && !(talk.hollow && talk.status === 'speaking') && talk.status !== 'reconnecting');
  const back = () => {
    if (bot) ui.openBot(bot.id, bot.chat_session === talk.session ? 'chat' : talk.session);
    else { ui.open({ project: talk.ws, kind: 'session', id: talk.session }); ui.popen = false; if (ui.isNarrow) ui.inspector = false; }
    // to the conversation itself, whatever view of the chat was open
    ui.paneTab = { key: `${talk.ws}:${talk.session}`, tab: 'chat' };
    setTimeout(() => document.querySelector('.talk-strip')?.scrollIntoView({ block: 'nearest' }), 60);
  };
</script>
<div class="talk-plaque" class:wait={waits} role="region" aria-label={t('talk.title')} data-talk-plaque>
  <button class="tp-go" onclick={back} title={t('talk.back')}>
    <TalkBars mode={talk.bars} level={talk.level} />
    <span class="ell" role="status">{calm ? t('talk.title') : talk.words} · {title}</span>
    <span class="tk-time">{talk.since ? clock((now - talk.since) / 1000) : ''}</span>
  </button>
  <button class="tp-end" disabled={talk.phase === 'ending'} onclick={() => talk.end()}><Icon name="phoneoff" size="s" />{t('talk.end')}</button>
</div>
