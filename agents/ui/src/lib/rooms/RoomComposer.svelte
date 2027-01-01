<!-- The field of a room: what the simple chat's field does — Enter, dictation, pictures by the paper clip, the camera, paste and drop —, and the list of the bots
     at `@`: at the start of the message or behind a name there; inside a sentence `@` opens nothing. The field is free as soon as a message is sent, and while the
     bots work: what is written then joins the same work. ■ stops the whole room. What does not fit is said before the press. Where the service takes files a file
     of any kind stands in it; one that cannot go stands in red with its reason, and nothing is sent until it is taken away. -->
<script lang="ts">
  import { tick } from 'svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import Icon from '../Icon.svelte';
  import Mic from '../Mic.svelte';
  import { randomKey } from '../flowsLite';
  import { pictureOf, readFile } from '../images';
  import { locale, t } from '../i18n';
  import { msg, phone, touch, ui } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { fullness } from '../viewport.svelte';
  import { applyInterim, insertAt, parseCommand, voice, type Interim, type VoiceCommand } from '../voice.svelte';
  import type { RoomBot } from '../roomsLite';
  import { givenBy, type Chosen, type Given } from '../uploads';
  import { hasFiles, iconOf, leaves, local, sizeWords } from './files';
  import type { OpenRoom } from './open.svelte';
  import { costSays } from './say';
  import { keep } from './kept';
  import { AND } from '../i18n/said';
  import { EVERY, namesAt } from './who';
  let { r }: { r: OpenRoom } = $props();
  const uid = $props.id();
  let ta = $state<HTMLTextAreaElement | null>(null), shelf = $state<HTMLElement | null>(null), fileInput = $state<HTMLInputElement | null>(null), cameraInput = $state<HTMLInputElement | null>(null);
  let full = $state(false), adding = $state(false), dragging = $state(false), alive = true;
  $effect(() => () => { alive = false; });
  const bots = $derived(r.bots), draft = $derived(r.draft), empty = $derived(!draft.text.trim() && !draft.files.length), no = $derived(r.unfit);
  // (the text outlives the app: a phone closes one that lies behind by itself)
  $effect(() => { keep(r.id, { text: draft.text.trim() ? draft.text : '' }); });
  const any = $derived(hasFiles()), why = $derived(!no.why ? '' : no.why === 'long' ? t('rm.r.too_long', { max: no.max.toLocaleString(locale()) }) : no.why === 'many' ? t(any ? 'rm.fl.many' : 'rm.c.many', { max: no.max }) : no.why === 'big' ? t('rm.c.big') : t(no.why === 'fix' ? 'rm.fl.fix' : 'rm.fl.heavy'));

  // ---------- the text
  function autoGrow() { if (!ta) return; ta.style.height = 'auto'; ta.style.height = Math.min(window.innerHeight < 480 ? 72 : 180, ta.scrollHeight) + 'px'; }   // short screen — up to three lines
  // (what was written before the room was left, a message that came back: the field is as high as they are)
  $effect(() => { void r.draft.text; void tick().then(autoGrow); });
  function caret(at: number) { void tick().then(() => { try { ta?.setSelectionRange(at, at); } catch { /* not in the page any more */ } autoGrow(); }); }
  export function focus() { ta?.focus({ preventScroll: true }); }
  /** the word a bot is named by: his name, else — two of one name, a name that ends too early — his handle */
  const word = (b: RoomBot) => (namesAt(`@${b.name}`, bots).to[0] === b.id && namesAt(`@${b.name}`, bots).at === b.name.length + 1 ? b.name : b.slug || b.name);
  /** A press on a face in the feed, "Ask": his name stands at the start of the message, once */
  export function ask(id: string) { if (!namesAt(r.draft.text, bots).to.includes(id)) return toggle(id); focus(); caret(r.draft.text.length); }
  /** "Ask again": his name and what he was asked stand in the field, and nothing goes by itself. Something is being written there already: his name alone */
  export function again(id: string, words: string) {
    const text = r.draft.text; if (text.slice(namesAt(text, bots).at).trim() || r.draft.files.length) return ask(id);
    r.draft.text = `@${word(r.bot(id))}, ${words}`; r.said = null; pick = null; focus(); caret(r.draft.text.length);
  }
  /** A press on a face over the field: the same; pressed while he is named there — away with it */
  export function toggle(id: string) {
    const text = r.draft.text, n = namesAt(text, bots), on = n.to.includes(id), to = on ? n.to.filter((x) => x !== id) : [...n.to, id], rest = text.slice(n.at).replace(/^[\s,;]+/, '');
    const head = to.map((x) => `@${word(r.bot(x))}`).join(', '); r.draft.text = head ? `${head}, ${rest}` : rest; r.said = null; pick = null;
    // (while the press lasts: a phone brings its keyboard up only then)
    if (!on) focus(); caret(r.draft.text.length);
  }

  // ---------- the list at "@"
  type Item = { id: string; name: string; hint: string; avatar: string };
  let pick = $state<{ from: number; to: number; items: Item[]; sel: number } | null>(null);
  /** between two names: what may stand before the next `@` (who.ts `GAP`) */
  const BETWEEN = new RegExp(`^[\\s,;]*(?:${AND}\\s+)?$`, 'iu');
  function suggest() {
    const text = r.draft.text, at = ta?.selectionStart ?? text.length, from = text.lastIndexOf('@', at - 1), q = text.slice(from + 1, at).toLowerCase(); pick = null;
    if (at < 1 || from < 0 || at !== ta?.selectionEnd || q.length > 80 || /[\n,;]/.test(q)) return; const head = text.slice(0, from), n = namesAt(head, bots); if (n.all || !BETWEEN.test(head.slice(n.at))) return;
    const items: Item[] = bots.filter((b) => !n.to.includes(b.id) && (b.name.toLowerCase().startsWith(q) || b.slug.toLowerCase().startsWith(q))).map((b) => ({ id: b.id, name: b.name, hint: b.id === r.shown?.lead ? t('rm.lead') : '', avatar: b.avatar }));
    if (!n.to.length && bots.length > 1 && [t('rm.c.every'), ...EVERY].some((w) => w.startsWith(q))) items.push({ id: '', name: t('rm.c.every'), hint: costSays(bots.length), avatar: '' });
    if (items.length) pick = { from, to: at, items, sel: 0 };
  }
  function choose(it: Item) {
    if (!pick) return; const { from, to } = pick, put = `@${it.id ? word(r.bot(it.id)) : it.name}, `, text = r.draft.text; r.draft.text = text.slice(0, from) + put + text.slice(to).replace(/^[\s,;]+/, ''); pick = null; r.said = null; focus(); caret(from + put.length);
  }
  function onKey(e: KeyboardEvent) {
    if (pick) {
      const n = pick.items.length;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); pick.sel = (pick.sel + (e.key === 'ArrowDown' ? 1 : n - 1)) % n; return; }
      if ((e.key === 'Enter' || e.key === 'Tab') && !e.shiftKey && !e.isComposing) { e.preventDefault(); choose(pick.items[pick.sel]); return; }
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); pick = null; return; }
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { if (touch()) return; e.preventDefault(); send(); }
  }
  function send() { if (adding) return; if (r.bare) { r.said = { words: t('rm.c.nothing'), to: '' }; return; } if (r.send()) pick = null; }

  // ---------- files; pictures alone where the service is from before them
  let line = Promise.resolve();
  /** …one behind another, in the order they were given: a photograph takes its time to grow smaller, and what is let go meanwhile waits for it */
  function take(l: Given[]) {
    if (!l.length) return; if (!any) return void pictures(l.map((x) => x.f)); adding = true;
    const mine = (line = line.then(async () => { for (const x of l) await r.attach(x.f, x.folder); }).catch((e) => toast(msg(e), 'bad')).then(() => { if (line === mine) adding = false; }));
  }
  async function pictures(list: File[]) {
    if (adding) return; adding = true; let other = false;
    try {
      for (const original of list) {
        const f = await pictureOf(original); if (!alive) return; if (!f) { other = true; continue; } if (f.size > 8 * 1024 * 1024) { toast(t('chat.tooBig', { name: f.name }), 'bad'); continue; }
        const read = await readFile(f); r.draft.files.push({ ...read, file: randomKey(), size: f.size, shown: true, have: 0, bad: '' });
      }
    } catch (e) { toast(msg(e), 'bad'); } finally { adding = false; }
    if (other) toast(t('rm.c.pictures'), 'bad');
  }
  // (there may be more of them than are seen: what was added last is in sight, or what does not fit)
  let had = 0; $effect(() => { const n = draft.files.length; if (n > had) void tick().then(() => (shelf?.querySelector('.rc-file.no') ?? shelf?.lastElementChild)?.scrollIntoView({ block: 'nearest' })); had = n; });
  const BAD = { empty: 'rm.fl.empty', folder: 'rm.fl.folder', gone: 'rm.fl.lost' }, reason = (f: Chosen) => (!f.bad ? sizeWords(f.size) : f.bad === 'big' ? t('rm.fl.big', { size: sizeWords(f.size, true) }) : t(BAD[f.bad]));
  function onPaste(e: ClipboardEvent) { const l = givenBy(e.clipboardData); if (!l.length) return; e.preventDefault(); take(l); }
  // (…one that is taken away keeps its place for a moment: what moves into it would get the second press of a hurried finger)
  let taken = ''; const isTaken = (file: string) => () => any && taken === file;
  export function drag(on: boolean) { dragging = on; }
  /** what was let go over the room */
  export function drop(d: DataTransfer) { take(givenBy(d)); }

  // ---------- dictation, as in the simple chat
  let interim: Interim | null = null;
  const selection = (): [number, number] => { const n = r.draft.text.length; return [ta?.selectionStart ?? n, ta?.selectionEnd ?? n]; };
  function insertText(piece: string) { const x = insertAt(r.draft.text, selection(), piece); r.draft.text = x.value; caret(x.caret); if (!touch()) focus(); }
  function onPartial(piece: string) { const x = applyInterim(r.draft.text, selection(), interim, piece); r.draft.text = x.value; interim = x.region; caret(x.caret); }
  function onVoice(piece: string) { if (interim) onPartial(''); const cmd = parseCommand(piece); if (cmd) void command(cmd).catch((e) => toast(msg(e), 'bad')); else insertText(piece); }
  async function command(cmd: VoiceCommand): Promise<void> {
    switch (cmd.kind) {
      case 'text': insertText(cmd.text); return;
      case 'send': if (empty || r.bare) toast(t('vc.nothingToSend'), 'bad'); else if (r.send()) toast(t('vc.sent')); return;
      case 'stop': if (!r.working) { toast(t('vc.notRunning'), 'bad'); return; } await r.stop(); toast(t('vc.stopped')); return;
      case 'clear': r.draft.text = ''; toast(t('vc.cleared')); return;
      case 'read': { const last = r.lines.findLast((l) => l.kind === 'answer' && l.text.trim()); if (!last) { toast(t('vc.noReply'), 'bad'); return; } if (!voice.ready) { toast(t('voice.speakNotReady'), 'bad'); return; } await voice.speak(`room:${r.id}:${last.n}`, last.text); return; }
      default: toast(t('vc.unsupportedHere'), 'bad');
    }
  }
  const picked = (e: Event & { currentTarget: HTMLInputElement }) => { const x = e.currentTarget; take(Array.from(x.files ?? []).map((f) => ({ f, folder: false }))); x.value = ''; };
</script>

{#snippet away(f: Chosen)}<button class="x" onclick={() => { taken = f.file; r.detach(f.file); }} aria-label={t('cmp.removeAttachment', { name: f.name })} title={t('cmp.removeAttachment', { name: f.name })}>×</button>{/snippet}

<div class="composer chat-composer room-composer" class:busy={r.working} class:dragging class:overfull={full} use:fullness={(f) => (full = f)} aria-busy={adding}>
  {#if why}<div class="composer-error" role="alert" data-unfit={no.why}>{why}</div>{/if}
  {#if draft.files.length}<div class="rc-thumbs" bind:this={shelf} class:files={draft.files.some((f) => !f.shown || f.bad)}>
    {#each draft.files as f (f.file)}
      {#if f.shown && !f.bad}<span class="rc-thumb" out:leaves|global={isTaken(f.file)}>{#if f.url}<img src={f.url} alt={f.name} />{:else}<img use:local={f.file} alt={f.name} />{/if}{@render away(f)}</span>
      {:else}<span class="rc-file" class:no={!!f.bad} data-bad={f.bad || undefined} out:leaves|global={isTaken(f.file)}><i><Icon name={iconOf(f)} size="s" /></i><span><b>{f.name}</b><small>{reason(f)}</small></span>{@render away(f)}</span>{/if}
    {/each}
  </div>{/if}
  <div class="composer-input"><textarea bind:this={ta} bind:value={r.draft.text} rows="2" placeholder={t('cmp.placeholderPhone')} aria-label={t('cmp.messageLabel')} aria-autocomplete="list" aria-controls={pick ? `${uid}-at` : undefined} aria-activedescendant={pick ? `${uid}-at-${pick.sel}` : undefined} onkeydown={onKey} oninput={() => { r.said = null; autoGrow(); suggest(); }} onclick={suggest} onblur={() => { pick = null; }} onpaste={onPaste}></textarea></div>
  <div class="composer-toolbar">
    <div class="composer-controls">{#if !touch()}<span class="composer-hint">{t('cmp.enterHint')}</span>{/if}</div>
    <div class="composer-actions">
      <input bind:this={fileInput} type="file" accept={any ? undefined : 'image/*'} multiple hidden onchange={picked} />
      <Mic onText={onVoice} {onPartial} cls="icon ghost composer-attach" />
      <button class="icon ghost composer-attach" title={t('chat.attach')} aria-label={t('chat.attach')} disabled={adding} onclick={() => fileInput?.click()}><Icon name="clip" /></button>
      {#if phone()}<input bind:this={cameraInput} type="file" accept="image/*" capture="environment" hidden onchange={picked} /><button class="icon ghost cam composer-attach" title={t('chat.camera')} aria-label={t('chat.camera')} disabled={adding} onclick={() => cameraInput?.click()}><Icon name="camera" /></button>{/if}
      {#if r.working}<button class="danger composer-send composer-stop" disabled={r.turns.every((x) => x.state === 'stopping')} aria-label={t('rm.stopAll')} title={t('rm.stopAll')} onmousedown={(e) => e.preventDefault()} onclick={() => void r.stop()}><Icon name="square" size="s" /></button>{/if}
      <button class="primary send composer-send" disabled={adding || empty || r.bare || !!no.why} aria-label={t('chat.send')} title={r.bare ? t('rm.c.nothing') : t('chat.send')} onmousedown={(e) => e.preventDefault()} onclick={send}><Icon name="send" size="s" /><span class="action-label">{t('chat.send')}</span></button>
    </div>
  </div>
  {#if pick}
    <div class="room-at" id="{uid}-at" role="listbox" aria-label={t('rm.picks')}>
      {#each pick.items as it, i (it.id)}<button class="ghost at" class:sel={i === pick.sel} id="{uid}-at-{i}" role="option" aria-selected={i === pick.sel} tabindex="-1" data-at={it.id || 'all'} onmousedown={(e) => e.preventDefault()} onclick={() => choose(it)}>{#if it.id}<BotAvatar avatar={it.avatar} size={24} compact />{:else}<span class="every"><Icon name="chat" size="s" /></span>{/if}<b>{it.name}</b>{#if it.hint}<span>{it.hint}</span>{/if}</button>{/each}
    </div>
  {/if}
</div>
