// The skills that go with a message: their texts stand before the owner's words, as in routines (routines.rs), behind a heading the feed folds them away by.
import type { Skill } from './api';
import { SKILLS_HEADS } from './i18n/said';

/** Whether a message begins with the skills that went with it */
export const withSkills = (text: string): boolean => SKILLS_HEADS.some((h) => text.startsWith(h));
/** A heading, then "## name — description" and the body of each; after "---" comes the question itself */
export function skillsBlock(names: readonly string[], all: readonly Skill[]): string {
  const parts = names.map((n) => all.find((x) => x.name === n)).filter((x): x is Skill => !!x).map((x) => `## ${x.name} — ${x.description.trim()}\n${x.body.trim()}\n`);
  return parts.length ? `${SKILLS_HEADS[0]}\n${parts.join('')}` : '';
}
/** What was chosen in a chat, and what its engine has read: kept beside its draft */
export interface SkillsKept { selected: string[]; sent: string[]; to: string; at: number }
const KEY = 'agents.skills.', words = (v: unknown): string[] => (Array.isArray(v) ? v : []);
export function skillsOf(id: string): SkillsKept { try { const v = JSON.parse(localStorage.getItem(KEY + id) || '{}'); return { selected: words(v.selected), sent: words(v.sent), to: typeof v.to === 'string' ? v.to : '', at: Number(v.at) || 0 }; } catch { return { selected: [], sent: [], to: '', at: 0 }; } }
export function keepSkills(id: string, s: SkillsKept): void { try { localStorage.setItem(KEY + id, JSON.stringify({ selected: s.selected, sent: s.sent, to: s.to || undefined, at: s.at || undefined })); } catch { /* the device keeps nothing */ } }
