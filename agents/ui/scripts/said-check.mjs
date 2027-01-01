// The words the app knows an error of a service by (src/lib/i18n/said.ts `SERVICE`, `REPORTS_HEADS`, `SKILLS_HEADS`, `EVERY`) are the services' own:
// each phrase is in an English text of theirs — a key of the dictionaries i18n/ru.json of cloudd, agents and agentd —, and the marks stand in their code.
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const root = new URL('../../../', import.meta.url);
const read = (p) => readFileSync(new URL(p, root), 'utf8');
const js = ts.transpileModule(read('agents/ui/src/lib/i18n/said.ts'), { compilerOptions: { module: 'ESNext', target: 'ES2022' } }).outputText;
const said = await import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`);
const texts = ['cloudd', 'agents', 'agentd'].flatMap((c) => Object.keys(JSON.parse(read(`${c}/i18n/ru.json`))));
const bad = said.SERVICE.filter((w) => !texts.some((t) => t.includes(w))).map((w) => `no service says ${JSON.stringify(w)}`);
const adapter = read('agentd/src/bots.rs');
for (const h of [...said.REPORTS_HEADS, ...said.SKILLS_HEADS]) if (!adapter.includes(JSON.stringify(h))) bad.push(`agentd/src/bots.rs does not know the heading ${JSON.stringify(h)}`);
if (!read('agents/src/reports.rs').includes(JSON.stringify(said.REPORTS_HEADS[0]))) bad.push(`agents/src/reports.rs writes another heading than ${JSON.stringify(said.REPORTS_HEADS[0])}`);
const every = /EVERY: \[&str; 4\] = (\[.*?\])/.exec(read('agents/src/roomtext.rs'))?.[1];
if (every !== JSON.stringify(said.EVERY).replaceAll('","', '", "')) bad.push(`agents/src/roomtext.rs has other words for everybody: ${every}`);
if (bad.length) { console.error(bad.join('\n')); process.exit(1); }
console.log(`said-check: ${said.SERVICE.length} phrases of the services, the headings and the words for everybody agree`);
