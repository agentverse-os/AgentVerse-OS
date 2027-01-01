<!-- The files that came with a message of the owner's in a chat of a workspace, under its words: a press downloads the file from the workspace, where it lies as the
     agent has it now; one that is gone keeps its name and says so. Without `at` — where the message has one line of a list: their names alone. -->
<script lang="ts">
  import FileChips from './FileChips.svelte';
  import Icon from './Icon.svelte';
  import { shownName } from './answerFiles';
  import { takeFile, type Place } from './answerLook.svelte';
  import { api } from './api';
  import { iconOf } from './fileLook';
  import type { SentFile } from './chatFence';
  import type { RoomFile } from './roomsLite';
  import './filechips.css';
  let { files, at }: { files: (Pick<SentFile, 'name'> & Partial<SentFile>)[]; at?: Place } = $props();
  const all = $derived(files.map((f): RoomFile => ({ file: f.path ?? '', name: shownName(f.name), mime: '', size: f.size ?? 0, shown: false, gone: false })));
</script>

{#if at}<div class="cf-sent" data-sent-files={files.length}><FileChips files={all} href={(f) => api.fsFileUrl(at.ws, f.file, true)} take={async (f) => (await takeFile(at, { path: f.file })) === 'gone'} /></div>
{:else}<span class="cf-names" data-sent-files={files.length}>{#each all as f, i (i)}<span title={f.name}><Icon name={iconOf(f)} size="s" /><b dir="auto">{f.name}</b></span>{/each}</span>{/if}
