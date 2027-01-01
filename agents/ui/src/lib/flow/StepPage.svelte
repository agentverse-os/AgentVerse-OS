<!-- The settings of a step where the scheme is a strip: on a phone a page over the one it was opened from — the workflow or its run —, on an unfolded Fold the lower
     part. The fields and the actions are StepForm's; here is what they do to the place: a copy takes the page, a step that is gone — deleted here, on another
     device, or its adding taken back — closes it. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { kindWord, stepName } from '../flowsLite';
  import { t } from '../i18n';
  import { toast, toasts } from '../toast.svelte';
  import { stepOf, type Step } from './graph';
  import { nav } from './nav.svelte';
  import { flows, type OpenFlow } from './open.svelte';
  import { iconOf } from './say';
  import FlowOver from './FlowOver.svelte';
  import StepForm from './StepForm.svelte';
  let { f, id, split, onclose }: { f: OpenFlow; id: string; split: '' | 'below' | 'beside'; onclose: () => void } = $props();
  const s = $derived(f.graph ? stepOf(f.graph, id) : null);
  /** the step as it last was: its page is still there for a moment after it has gone */
  let last = $state.raw<Step | null>(null); $effect.pre(() => { if (s) last = s; });
  /** its adding was taken back by the button of this very page */
  let undone = false; function undo() { undone = true; f.undo(); }
  // gone by itself: another device has deleted it. The page goes away under the owner's eyes, so it is said — once: "Delete" of the form has said it and closed the
  // page already, as has the loss of what was typed in it (`nav.up`: closed twice at once it is one page back)
  $effect(() => { const gone = !s && !!f.graph; if (gone) untrack(() => {
    if (!undone && last) { const step = stepName(last), known = [t('fl.sv.lostStep', { step }), t('fl.c.deleted', { step })]; if (!toasts.list.some((x) => known.includes(x.text))) toast(known[1], 'info'); } onclose();
  }); });
  // the form has chosen another step — its copy: the page is that one's from now on
  let was = { id: '', sel: null as string | null };
  $effect(() => { const now = id, sel = f.sel, there = !!sel && !!f.graph && !!stepOf(f.graph, sel); untrack(() => {
    if (was.id !== now) { was.id = now; undone = false; f.sel = now; } else if (sel !== was.sel && sel !== now && there) nav.to({ ...nav.at, step: sel! }, 'swap'); was.sel = f.sel;
  }); });
</script>

{#if last}<FlowOver {split} icon={iconOf(last)} title={split ? stepName(last) : kindWord(last.kind)} undo={split ? undefined : { can: f.canUndo, run: undo }} first {onclose}>{#if s}<StepForm {f} {id} {onclose} upright={flows.laid === 'list'} />{/if}</FlowOver>{/if}
