<!-- The schedule of "Start": the picker of the app (ui/WhenPick.svelte: how often, at what time, the next three starts) on the scheme that is open. What it hands
     over is the scheme's at once. Here is what the workflow has beside it: its clock, whether it is switched on, the service's own word of the schedule it has. In a
     box on a card (`onclose`: Escape closes it), unfolded on the page of the step. -->
<script lang="ts">
  import WhenPick from '../ui/WhenPick.svelte';
  import type { Step } from './graph';
  import type { OpenFlow } from './open.svelte';
  import { problemWords, theirs } from './say';
  let { f, s, onclose }: { f: OpenFlow; s: Step; onclose?: () => void } = $props();
  const id = $derived(s.id), cron = $derived(typeof s.cron === 'string' ? s.cron.trim() : '');
  const off = $derived(!f.row?.enabled && !!f.row);
  /** the service's own word of the schedule it has */
  const fault = $derived.by(() => { const p = f.problems.find((x) => x.step === id && (x.code === 'schedule' || x.code === 'never')); return p ? { kind: p.code === 'schedule' ? ('bad' as const) : ('never' as const), text: problemWords(p, f.graph, f.ws) } : null; });
</script>

<WhenPick {cron} clock={theirs} {off} {fault} {onclose} onpick={(v) => { if ('cron' in v) f.set(id, { cron: v.cron }); }} />
