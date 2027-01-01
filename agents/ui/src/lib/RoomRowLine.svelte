<!-- A room in the list of the section "Bots", by the look of a bot's line: `bline` is what the schemes know such a line by, the styles of sections/Bots.svelte are
     its own and do not reach here. The faces in the width of a portrait, the name with "room · 3" in the place of a role, under it what the room does in the words
     of a bot. -->
<script lang="ts">
  import Icon from './Icon.svelte';
  import RoomFaces from './RoomFaces.svelte';
  import { t, tn } from './i18n';
  import { ago, data } from './state.svelte';
  import { marks, roomKey } from './readMarks.svelte';
  import { unsent } from './unsent.svelte';
  import Unseen from './Unseen.svelte';
  import type { RoomRow } from './roomsLite';
  let { room, active, onpick, onmenu }: { room: RoomRow; active: boolean; onpick: () => void; /** "Mark as read", "Mark as unread" */ onmenu?: (el: HTMLElement) => void } = $props();
  const n = $derived(marks.n(roomKey(room.id)));
  const faces = $derived(room.bots.map((id) => { const b = data.bot(id); return { avatar: b?.avatar ?? '', name: b?.name ?? '' }; }));
  const up = $derived(data.project(room.workspace)?.status === 'running');
  /** what of his has not reached it: that it was refused comes before everything, that it waits — behind what waits for him */
  const his = $derived(data.knows('room_files') === true ? unsent.of.get(room.id) : undefined), warn = $derived(his === 'refused' || room.state === 'waiting');
  const says = $derived(his === 'refused' || (his && room.state !== 'waiting' && !room.problem) ? t(`rm.row.${his}`) : room.problem === 'workspace_gone' ? t('rm.noWs') : room.state === 'waiting' ? t('bots.st.waiting', { n: room.count }) : room.state === 'working' ? t('bots.st.working', { n: room.count }) : !up ? t('bots.st.stopped') : room.last ? t('bots.st.quietFor', { when: ago(room.last.at) }) : t('bots.st.quiet'));
</script>

<button class="bline rline" class:on={active} class:fresh={n > 0} data-room={room.id} data-room-state={room.state} aria-current={active ? 'true' : undefined} onclick={onpick} oncontextmenu={(e) => { if (!onmenu) return; e.preventDefault(); onmenu(e.currentTarget as HTMLElement); }}>
  <RoomFaces bots={faces} tile />
  <span class="body"><span class="l1"><b title={room.name}>{room.name}</b><span class="kind" title={tn('rm.bots', room.bots.length)}>{t('rm.kind')} · {room.bots.length}</span></span>
    <span class="l2"><span class="st" class:warn><span class="dot" class:waiting={warn} class:working={room.state === 'working'}></span>{says}</span></span></span>
  {#if n}<Unseen {n} />{/if}
  {#if !active}<Icon name="chevronRight" size="s" />{/if}
</button>

<style>
  .rline { display: flex; align-items: center; justify-content: flex-start; gap: 10px; width: 100%; height: auto; min-height: 48px; padding: 7px 8px; border: 1px solid transparent; border-radius: var(--r-2); background: transparent; color: var(--fg-1); text-align: left; white-space: normal; --ring: var(--bg-1); }
  .rline:hover { background: var(--bg-3); border-color: transparent; --ring: var(--bg-3); }
  .rline.on { background: var(--bg-3); box-shadow: inset 0 0 0 1px var(--line-2); --ring: var(--bg-3); }
  .rline > :global(svg) { flex: none; color: var(--fg-3); }
  .body { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 1px; }
  .l1 { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
  /* (sixty letters would be five lines of a narrow list: two, and the rest in the title) */
  .l1 b { flex: 1 1 auto; min-width: 0; font-weight: 600; font-size: 13.5px; line-height: 1.3; overflow-wrap: anywhere; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .kind { flex: none; font-size: 11.5px; font-weight: 400; color: var(--fg-3); }
  .l2 { display: flex; align-items: center; min-width: 0; font-size: 12px; font-weight: 400; color: var(--fg-3); }
  .st { flex: 0 1 auto; min-width: 0; display: flex; align-items: center; gap: 6px; overflow-wrap: anywhere; } .st.warn { color: var(--warn-text, var(--warn)); }
  @media (max-width: 599px) { .rline { min-height: 56px; padding: 10px; } }
</style>
