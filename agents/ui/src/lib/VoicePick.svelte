<!-- The voices of the live model: a list to choose from, each with a sign that lets one hear it — one sentence, at a press alone. The two that were heard in the
     trial and the model's own stand first, the rest unfold; the chosen one is always in sight. For a bot — "Voice in a conversation" of his settings —, and for the
     chats that are no bots' ("Settings → Voice"). -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import { voiceTry, type TryAt } from './talkTry.svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import './talk.css';
  // `voice` — '' is the model's own; `at` — where one may listen, null — nowhere now; `say` — the sentence
  let { voice, voices, at, say, busy = false, labelledby, onpick }: { voice: string; voices: string[]; at: TryAt | null; say: string; busy?: boolean; labelledby?: string; onpick: (v: string) => void } = $props();
  const uid = $props.id();
  const FIRST = ['juniper', 'cove', ''];
  let open = $state(false);
  const first = $derived([...voices.filter((v) => FIRST.includes(v)), '']);
  const rest = $derived(voices.filter((v) => !FIRST.includes(v)));
  const shown = $derived(open ? [...first, ...rest] : [...first, ...rest.filter((v) => v === voice)]);
  const nameOf = (v: string) => (v ? v[0].toUpperCase() + v.slice(1) : t('tl.voice.default'));
  const wordOf = (v: string) => (v === '' ? t('tl.voice.d.default') : FIRST.includes(v) ? t(`tl.voice.d.${v}`) : '');
  const hear = (v: string) => { if (voiceTry.now === v) voiceTry.stop(); else if (at) void voiceTry.play(at, v, say); };
  onDestroy(() => voiceTry.stop());
</script>
<div class="vp" role="radiogroup" aria-labelledby={labelledby} aria-label={labelledby ? undefined : t('tl.voice')} data-voice-pick>
  {#each shown as v (v)}
    <div class="vp-row" class:on={v === voice} data-voice={v || 'default'}>
      <button type="button" class="vp-play" class:busy={voiceTry.now === v && !voiceTry.speaks} disabled={!at} aria-label={t(voiceTry.now === v ? 'tl.voice.stop' : 'tl.voice.play', { name: nameOf(v) })} title={t(voiceTry.now === v ? 'tl.voice.stop' : 'tl.voice.play', { name: nameOf(v) })} onclick={() => hear(v)}><Icon name={voiceTry.now === v ? 'square' : 'play'} size="s" /></button>
      <label class="vp-name"><input type="radio" name="{uid}-voice" value={v} checked={v === voice} disabled={busy} onchange={() => onpick(v)} /><span><b>{nameOf(v)}</b>{#if wordOf(v)}<small>{wordOf(v)}</small>{/if}</span>{#if v === voice}<em>{t('tl.voice.chosen')}</em>{/if}</label>
    </div>
  {/each}
  {#if !open && rest.some((v) => v !== voice)}<button type="button" class="vp-more" onclick={() => (open = true)} data-voice-more>{t('tl.voice.more', { n: rest.filter((v) => v !== voice).length })}<Icon name="chevD" size="s" /></button>{/if}
</div>
{#if voiceTry.error}<p class="vp-note bad" role="alert" data-voice-error>{voiceTry.error}</p>
{:else}<p class="vp-note" data-voice-note>{at ? t('tl.voice.note') : t('tl.voice.off')}</p>{/if}
