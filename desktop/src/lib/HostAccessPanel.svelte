<script lang="ts">
  // "Access to the server" in the app window: what the app's compose asks beyond an ordinary container, which service asks,
  // and whether the owner allowed it; "What it sees" of an app that reads Docker through the core; the way back (withdraw)
  // and, for an acceptance the core recorded itself at the update, the owner's own confirmation. Nothing here stops or
  // redeploys an app — except "Reinstall", which the owner presses himself.
  import { api, type AppView, type DockerScope } from './api';
  import type { Consent } from './consent.svelte';
  import { itemsOf, levelOf, detailOf, textOf, stateOf, acceptedOf, consentItems, SCOPES } from './hostAccess';
  import { titleOf } from './store-utils';
  import { t } from './i18n.svelte';
  let { app, busy, run, consent, onchange }: { app: AppView; busy: string; run: (label: string, f: () => Promise<unknown>) => void; consent: Consent; onchange: (v: AppView) => void } = $props();
  const docker = $derived(app.docker_access?.mode === 'read' ? app.docker_access : null);
  // the docker_read line is drawn as the "What it sees" row when the app reads Docker through the core
  const items = $derived(itemsOf(app).filter(i => !(docker && i.code === 'docker_read')));
  const dockerItem = $derived(itemsOf(app).find(i => i.code === 'docker_read') ?? null);
  const accepted = $derived(acceptedOf(app));
  const lvlLabel = (l: string) => (l === 'danger' ? t('hostAccess.badge.danger') : l === 'warn' ? t('hostAccess.badge.warn') : t('hostAccess.level.info'));
  function withdraw() {
    if (!confirm(t('hostAccess.withdrawConfirm', { title: titleOf(app) }))) return;
    run(t('app.busySave'), () => api.setHostAccess(app.name, []));
  }
  async function keep() {
    const v = await consent.ask(app, titleOf(app), consentItems(app, []), 'keep');
    if (v) onchange(v);
  }
  const scope = (s: DockerScope) => { if (docker && s !== docker.scope) run(t('app.busySave'), () => api.setDockerAccess(app.name, s)); };
</script>

<section class="card hacc" aria-labelledby="hacc-title-{app.name}">
  <h3 id="hacc-title-{app.name}">{t('hostAccess.title')}</h3>
  <ul class="items">
    {#each items as i (i.key)}
      {@const lvl = levelOf(i)}
      {@const st = stateOf(app, i)}
      <li class="item" data-key={i.key} data-level={lvl}>
        <span class="lvl {lvl}" role="img" aria-label={lvlLabel(lvl)}></span>
        <div class="body">
          <div class="what">{textOf(i)}{#if i.detail}{' '}<code class="detail">{detailOf(i)}</code>{/if}</div>
          <div class="meta">{#if i.service}<span class="svc">{t('hostAccess.service', { service: i.service })}</span>{/if}{#if st}<span class="state {st}">{t(`hostAccess.state.${st}`)}</span>{/if}</div>
        </div>
      </li>
    {/each}
    {#if docker}
      {@const dl = dockerItem ? levelOf(dockerItem) : 'info'}
      {@const ds = dockerItem ? stateOf(app, dockerItem) : null}
      <li class="item docker" data-level={dl}>
        <span class="lvl {dl}" role="img" aria-label={lvlLabel(dl)}></span>
        <div class="body">
          <div class="what">{t('hostAccess.code.docker_read')}</div>
          {#if dockerItem?.service || ds}<div class="meta">{#if dockerItem?.service}<span class="svc">{t('hostAccess.service', { service: dockerItem.service })}</span>{/if}{#if ds}<span class="state {ds}">{t(`hostAccess.state.${ds}`)}</span>{/if}</div>{/if}
          <div class="sees">
            <span class="muted" id="hacc-sees-{app.name}">{t('hostAccess.sees')}</span>
            <span class="segc" role="group" aria-labelledby="hacc-sees-{app.name}">
              {#each SCOPES as s (s)}<button class="sg" class:on={docker.scope === s} aria-pressed={docker.scope === s} disabled={!!busy} onclick={() => scope(s)}>{t(`hostAccess.scope.${s}`)}</button>{/each}
            </span>
          </div>
          {#if docker.endpoint && !docker.legacy_proxy}<div class="meta"><span class="svc">{t('hostAccess.dockerEndpoint')}</span> <code class="detail">{docker.endpoint.replace(/^unix:\/\//, '')}</code></div>{/if}
          {#if app.installed && docker.legacy_proxy}
            <div class="legacy">
              <span class="state legacy">{t('hostAccess.legacyProxy')}</span>
              <button disabled={!!busy} onclick={() => run(t('hostAccess.reinstalling'), () => api.install(app.name))}>{t('hostAccess.reinstall')}</button>
            </div>
          {/if}
        </div>
      </li>
    {/if}
  </ul>
  {#if accepted.length}
    <div class="row acts">
      {#if app.host_access_legacy}<button disabled={!!busy} onclick={keep}>{t('hostAccess.keep')}</button>{/if}
      <button class="withdraw" disabled={!!busy} onclick={withdraw}>{t('hostAccess.withdraw')}</button>
    </div>
  {/if}
</section>

<style>
  .hacc { display: flex; flex-direction: column; gap: 8px; margin: 0 0 12px; min-width: 0; }
  h3 { margin: 0; font-size: 1rem; }
  .items { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
  .item { display: flex; gap: 8px; align-items: baseline; min-width: 0; }
  .body { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 2px; }
  .what { line-height: 1.4; overflow-wrap: anywhere; }
  .detail { word-break: break-all; }
  .meta { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 10px; font-size: .8rem; line-height: 1.35; }
  .svc { color: var(--muted); overflow-wrap: anywhere; }
  .lvl { flex: none; width: 8px; height: 8px; border-radius: 50%; background: currentColor; color: var(--muted); transform: translateY(-1px); }
  .lvl.danger { color: var(--bad); } .lvl.warn { color: var(--warn); }
  .state { color: var(--muted); overflow-wrap: anywhere; }
  .state.pending { color: var(--ink); font-weight: 500; }
  .state.legacy { color: var(--warn); }
  .sees { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; margin-top: 4px; }
  .legacy { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; margin-top: 6px; font-size: .85rem; }
  .acts { margin-top: 2px; }
  @container win (max-width: 640px) { .acts button, .legacy button { min-height: 40px; } }
</style>
