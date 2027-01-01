<!-- The first press of "Conversation": the conversations by voice are off until the owner has read what they mean — who may give the agent a task, where the
     sound goes, what Claude Code asks Anthropic — and turned them on. For the voice through the gate, of the bots and of the chats without one of their own, he
     is asked apart, once: what goes to OpenAI though the bot may work on Claude, by whose sign-in, what it costs. -->
<script lang="ts">
  import { talk } from './talk.svelte';
  import { voiceOf } from './talks';
  import { t } from './i18n';
  import { dialog } from './ui/dialog';
  import Icon from './Icon.svelte';
  import './talk.css';
  const close = () => { if (!talk.saving) talk.asking = null; };
  const v = $derived(talk.asking?.voice);
  const limits = $derived({ m: talk.settings?.minutes ?? 60, s: Math.round((talk.settings?.silence ?? 120) / 60 * 10) / 10 });
</script>
<div class="talk-ask" role="presentation" onclick={(e) => { if (e.target === e.currentTarget) close(); }}>
  <div class="ta-box" role="dialog" aria-modal="true" aria-labelledby="talk-ask-title" tabindex="-1" use:dialog={close}>
    {#if v?.live}
    <h3 id="talk-ask-title"><Icon name="talk" /> <span>{v.bot ? t('tl.ask.title', { who: v.name ?? '' }) : t('tl.ask.titleChat')}</span></h3>
    <p>{t(v.bot ? 'tl.ask.what' : 'tl.ask.whatChat')}</p>
    <p class="ta-warn"><Icon name="alert" size="s" /><span data-talk-goes>{v.works ? t(v.bot ? 'tl.ask.though' : 'tl.ask.thoughChat', { engine: v.works }) : t('tl.ask.goes')}{v.bot ? ` ${t('tl.ask.self')}` : ''}</span></p>
    <p class="muted sm">{t('tl.ask.price', limits)}</p>
    <p class="muted sm">{t('tl.ask.screen')}</p>
    {:else}
    <h3 id="talk-ask-title"><Icon name="talk" /> {t('talk.ask.title')}</h3>
    <p>{t('talk.ask.what', voiceOf(v?.kind))}</p>
    <p class="ta-warn"><Icon name="alert" size="s" /><span>{t('talk.ask.who')}</span></p>
    <p>{t('talk.ask.sound')}</p>
    <p class="muted sm">{t('talk.ask.limits', limits)}</p>
    {/if}
    <div class="ta-acts">
      <button onclick={close} disabled={talk.saving}>{t('rt.cancel')}</button>
      <button class="primary" onclick={() => talk.allow()} disabled={talk.saving} data-talk-allow>{t(v?.live ? 'tl.ask.yes' : 'talk.ask.yes')}</button>
    </div>
  </div>
</div>
