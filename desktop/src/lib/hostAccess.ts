// The host-access passport of a Store app in words: a sentence per code, the level of an app, the order of the items, what
// still needs the owner's consent. The core decides what an app asks (the compose it is about to deploy is the only source of
// truth); this module only says it. Texts — i18n/messages/hostaccess.ts.
import type { AppView, HostAccessItem, HostAccessLevel, DockerScope } from './api';
import { t } from './i18n.svelte';

/** Every code the contract names, in the order the items are shown inside one level: control of the whole server first. */
export const CODES = ['privileged', 'docker_socket', 'installer_env', 'legacy_docker_proxy', 'platform_label', 'foreign_file', 'unknown', 'host_root', 'host_system_path', 'host_path', 'host_network', 'host_pid', 'host_ipc', 'host_userns', 'host_cgroup',
  'shared_namespace', 'device', 'capability', 'unconfined', 'runtime', 'foreign_network', 'foreign_volume', 'nested_bind', 'container_name', 'network_alias', 'network_setting', 'log_driver', 'published_port', 'build', 'docker_read', 'gpu', 'sysctl'] as const;
export const SCOPES: readonly DockerScope[] = ['own', 'apps', 'all'];
const RANK: Record<HostAccessLevel, number> = { danger: 2, warn: 1, info: 0 };

/** The level as the UI treats it: a level the contract does not name is taken as `danger` — an unknown answer must not make an
 *  item look harmless or let it pass without consent. */
export const levelOf = (i: HostAccessItem): HostAccessLevel => (i.level === 'warn' || i.level === 'info' ? i.level : 'danger');
/** The sentence for an item; a code this build has no text for is shown by its name. */
export const textOf = (i: HostAccessItem): string => ((CODES as readonly string[]).includes(i.code) ? t(`hostAccess.code.${i.code}`) : i.code);
/** What an item is about, as the owner reads it: the core says it in English alone, for it is a part of the key the owner agrees to. */
export const detailOf = (i: HostAccessItem): string => (i.detail ?? '').replace(/ \(stack directory\)$/, () => ` (${t('hostAccess.stackDir')})`);
/** Danger first, then warn, then info; inside a level — the order of CODES (unknown codes last), then the detail. */
export function sorted(items: HostAccessItem[]): HostAccessItem[] {
  const pos = (c: string) => { const k = (CODES as readonly string[]).indexOf(c); return k < 0 ? CODES.length : k; };
  return [...items].sort((a, b) => RANK[levelOf(b)] - RANK[levelOf(a)] || pos(a.code) - pos(b.code) || (a.detail ?? '').localeCompare(b.detail ?? ''));
}
/** The items of an app; [] for a core that does not send them. */
export const itemsOf = (a: AppView): HostAccessItem[] => (Array.isArray(a.host_access) ? sorted(a.host_access) : []);
/** A core that knows the passport sends `host_access` (an empty list when nothing is asked); an older one does not. */
export const knowsPassport = (a: AppView): boolean => Array.isArray(a.host_access);
export const acceptedOf = (a: AppView): string[] => (Array.isArray(a.host_access_accepted) ? a.host_access_accepted : []);
/** Blocking: `danger` or `warn` and not accepted by the owner — a deploy is refused until he agrees. */
export const isBlocking = (i: HostAccessItem, accepted: string[]): boolean => levelOf(i) !== 'info' && !accepted.includes(i.key);
export const blockingOf = (a: AppView): HostAccessItem[] => { const acc = acceptedOf(a); return itemsOf(a).filter(i => isBlocking(i, acc)); };
/** The highest level among all items, accepted ones too: what the app can do once it runs (the "access to the server" badge). */
export function levelOfApp(a: AppView): HostAccessLevel | null {
  const items = itemsOf(a); return items.length ? levelOf(items[0]) : null;
}
/** The highest level among the items that still wait for the owner's consent; null — nothing waits. */
export function pendingLevel(a: AppView): HostAccessLevel | null {
  const b = blockingOf(a); return b.length ? levelOf(b[0]) : null;
}
/** The badge of an app in the Store list and in its window: `danger` → full access, `warn` → access, only `info` → none. */
export function badgeOf(a: AppView): { cls: 'bad' | 'warn'; label: string; title: string } | null {
  const lvl = levelOfApp(a);
  if (lvl !== 'danger' && lvl !== 'warn') return null;
  const title = itemsOf(a).map(i => (i.detail ? `${textOf(i)}: ${detailOf(i)}` : textOf(i))).join('\n');
  return lvl === 'danger' ? { cls: 'bad', label: t('hostAccess.badge.danger'), title } : { cls: 'warn', label: t('hostAccess.badge.warn'), title };
}
/** What one item's line says about its state: accepted by the owner, accepted by the core at the update (to review), waiting. */
export function stateOf(a: AppView, i: HostAccessItem): 'accepted' | 'legacy' | 'pending' | null {
  if (levelOf(i) === 'info') return null;
  if (!acceptedOf(a).includes(i.key)) return 'pending';
  return a.host_access_legacy ? 'legacy' : 'accepted';
}
/** What the consent dialog lists: the items asked about plus, when the acceptance was recorded by the core itself, the items it
 *  accepted — the owner's consent replaces the whole set and makes it his, so he sees all of it. */
export function consentItems(a: AppView | null, asked: HostAccessItem[]): HostAccessItem[] {
  const out = [...asked];
  if (a?.host_access_legacy) for (const i of itemsOf(a)) if (levelOf(i) !== 'info' && acceptedOf(a).includes(i.key) && !out.some(o => o.key === i.key)) out.push(i);
  return sorted(out);
}
/** The accepted set after the owner agreed to `items`: what was accepted before plus the shown keys. */
export const withKeys = (accepted: string[], items: HostAccessItem[]): string[] => [...new Set([...accepted, ...items.map(i => i.key)])];
