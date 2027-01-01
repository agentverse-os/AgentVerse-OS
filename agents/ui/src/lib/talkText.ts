// What the voice of a talk writes for the eyes: commands and code between ``` — it does not say them, it says "here are the commands, they are on the
// screen". Claude Code gives each line of a talk as one row of text: the ends of the rows of a block are gone ("``` ls ls -la tree ```"), and pasted so
// it is another command. A block of commands is put back into rows here. No Svelte: read by node in the checks.

/** A stretch of a line as it stands in its text: said aloud, or a block for the eyes (`code`). */
export interface Part { from: number; to: number; code?: string; lang?: string }

const words = (s: string) => new Set(s.split(' '));
/** What may stand right after ``` as the name of a language: any other word there is of the code. */
const LANGS = words('sh bash shell zsh fish console terminal powershell ps1 bat cmd python py js javascript jsx ts typescript tsx json yaml yml toml ini env html css scss sql go rust rs java kotlin c cpp c++ csharp cs php ruby rb swift lua perl r scala dart dockerfile makefile nginx xml svg graphql diff text txt plaintext markdown md mermaid');

export function parts(text: string): Part[] {
  const out: Part[] = []; let at = 0;
  for (const m of text.matchAll(/```(?!`)([\s\S]*?)(?:```|$)/g)) {
    if (m.index > at) out.push({ from: at, to: m.index });
    const name = /^[\w+#.-]+(?=\s)/.exec(m[1])?.[0] ?? ''; const lang = LANGS.has(name.toLowerCase()) ? name.toLowerCase() : '';
    at = m.index + m[0].length;
    out.push({ from: m.index, to: at, code: m[1].slice(lang.length).replace(/^[ \t]*\n?/, '').trimEnd(), lang });
  }
  if (at < text.length) out.push({ from: at, to: text.length });
  return out;
}

// ---- the rows of a block of commands ----

const SHELL = words(' sh bash shell zsh fish console terminal powershell ps1 bat cmd');
/** Commands with a command of their own after them ("git status"); of them — those that take a list of names ("apt install git curl"). */
const PACKAGERS = words('apt apt-get aptitude dnf yum zypper apk pacman snap flatpak brew winget choco scoop npm pnpm yarn bun pip pip3 pipx uv poetry conda gem bundle composer cargo rustup');
const TOOLS = new Set([...PACKAGERS, ...words('git gh docker docker-compose podman kubectl helm systemctl service ufw ip tmux go terraform')]);
/** Commands that are nothing without a name, a path or a word. */
const WANT = words('cd mkdir rmdir touch cat less more head tail nano vim vi code rm cp mv ln chmod chown chgrp source man which whereis type kill pkill killall tar zip unzip gzip gunzip ssh ssh-copy-id scp rsync sftp curl wget ping dig nslookup traceroute grep egrep rg sed awk find locate export unset alias echo printf npx bunx uvx dpkg bash sh copy move del taskkill');
/** The rest. */
const PLAIN = words('ls pwd tree clear exit history whoami id uname lsb_release hostname uptime date cal df du free lsblk lscpu lsusb lspci dmesg top htop ps jobs who mount umount lsof ss netstat ifconfig journalctl crontab python python3 node deno ruby php java javac mvn gradle make cmake gcc g++ rustc perl psql mysql sqlite3 redis-cli mongosh openssl sort uniq wc diff cut tr tee reboot shutdown screen nvidia-smi ssh-keygen ssh-add passwd useradd usermod groupadd su ffmpeg claude codex cls ipconfig tasklist systeminfo');
/** The command itself comes after them. */
const BEFORE = words('sudo doas env time nohup exec xargs watch nice timeout');
/** They begin a command wherever they stand: nobody calls a folder, a branch or a service so. */
const HARD = words('sudo cd ls mkdir cat echo export source chmod chown rm cp mv touch pwd clear exit');
/** …and what they do is not undone: a guess must not make a command of them out of the words of another one ("ssh host rm -r a", "echo rm -r a"). */
const HARSH = words('rm mv cp chmod chown dd mkfs shred kill pkill killall reboot shutdown del rmdir');
/** Commands that are packages as often. */
const PACKAGES = words('git gh curl wget tree htop docker docker-compose podman kubectl helm vim nano code node npm pnpm yarn bun deno python python3 pip pip3 pipx uv poetry ruby php java go cargo rustup make cmake gcc g++ tmux screen zip unzip rsync ffmpeg openssl psql mysql sqlite3 lsof traceroute composer terraform claude codex');
const LISTED = words('install i add remove uninstall purge reinstall upgrade update search show info');
const SUBS = new Set([...LISTED, ...words('init clone commit push pull fetch merge rebase checkout switch branch status log diff config remote stash reset tag run start stop restart reload build test ci up down ps images exec logs compose enable disable list create apply get describe login dev new publish mod autoremove rm rmi inspect')]);
/** Whose name comes after which word of whose. */
const NAMED: [RegExp, RegExp][] = [
  [/^(?:systemctl|service)$/, /^(?!daemon-reload|list)/], [/^(?:docker|docker-compose|podman|kubectl)$/, /^(?:run|start|stop|restart|rm|rmi|logs|exec|pull|inspect|kill|build|create|delete|describe|get)$/],
  [/^git$/, /^(?:checkout|switch|merge|rebase|clone|add|rm|mv|show)$/], [/^(?:npm|pnpm|yarn|bun)$/, /^(?:run|exec|dlx|create)$/],
];
const VERSION = /^(?:-v|-V|--version|version|--help)$/;
const TOKEN = /(?:[^\s"'`\\]|\\.|"(?:[^"\\]|\\.)*"|'[^']*'|`[^`]*`)+/g;
const under = (w: string, next = '') => TOOLS.has(w) && SUBS.has(next) && (!/^(?:ps|images|exec|logs|compose|rmi)$/.test(next) || /^(?:docker|docker-compose|podman|kubectl)$/.test(w));
const known = (w: string) => TOOLS.has(w) || WANT.has(w) || PLAIN.has(w) || BEFORE.has(w) || /^[A-Z][a-z]+-[A-Z]\w+$/.test(w);

/** Whether word `w` begins a command of its own after the words of the present one (`cmd`, without "sudo" and the like). */
function begins(w: string, next: string | undefined, prev: string, cmd: string[]): boolean {
  if (!cmd.length) return false;
  const [tool, ...more] = cmd; const own = more.filter((x) => !x.startsWith('-')); const same = w === tool; const wants = WANT.has(tool) && !own.length;
  if (w === '$' || w.startsWith('#')) return true;
  // (a variable for the command after it; a script made runnable, and run)
  if (!known(w)) return (/^[A-Z_][A-Z0-9_]*=/.test(w) && !!next && known(next) && (!wants || tool === 'cd' || VERSION.test(prev)) && prev !== '-e') || (w.startsWith('./') && (own.includes(w) || own.includes(w.slice(2))));
  if (/^(?:\d?>{1,2}|&>|<|--|-exec|-c|-m)$/.test(prev) || (tool === 'journalctl' && prev === '-u')) return false;
  if (!own.length && VERSION.test(prev) && (!WANT.has(tool) || prev.length > 2)) return true;
  if (wants) return tool === 'cd' && (HARD.has(w) || (under(w, next) && !HARSH.has(next!)));
  if (HARSH.has(w) && /^(?:ssh|echo|printf|watch|su)$/.test(tool) && !more.some((x) => /^["'$>]/.test(x))) return false;
  if (TOOLS.has(tool) && (!own.length || (own.length === 1 && own[0] === 'compose'))) return false;
  // (what is run inside of a container)
  if (/^(?:docker|podman|kubectl)$/.test(tool)) { const at = own.findIndex((x) => x === 'exec' || x === 'run'); if (at >= 0 && own.length - at < 3 && !same && w !== 'sudo' && (own[at] === 'exec' || more.some((x) => /^-\w*[it]/.test(x)) || own.length - at < 2)) return false; }
  const list = PACKAGERS.has(tool) && LISTED.has(own[0]) && !(/^(?:apt|apt-get|dnf|yum|zypper|apk)$/.test(tool) && own[0].startsWith('up'));
  if (list || tool === 'which') {
    // ("apt install" wants a name, "npm install" does not)
    const names = list ? own.slice(1) : own; const whole = names.length > 0 || /^(?:npm|pnpm|yarn|bun|bundle|composer|poetry|uv)$/.test(tool);
    if (names.includes(w) || (whole && !PACKAGES.has(w)) || (!list && same)) return true;
    return (whole || same) && !!next && (VERSION.test(next) || under(w, next) || (list ? /^-[a-zA-Z]+$/.test(next) && !/^-(?:y|q+|g|D|S|U|E|f)$/.test(next) : next.startsWith('-')) || (!TOOLS.has(w) && /[./:](?!io$)/.test(next)));
  }
  return !(own.length === 1 && !same && !HARD.has(w) && NAMED.some(([t, o]) => t.test(tool) && o.test(own[0])));
}
/** A comment ends where a command surely begins: "# install git git --version". */
const surely = (w: string, next = '') => /^(?:sudo|cd|ls|pwd)$/.test(w) || (known(w) && (/^[-"'~$*]|[./=]/.test(next) || under(w, next) || (w === 'mkdir' && !!next)));

/** The rows of a block. One that came with its rows, or is no list of commands that can be told from one another, stays as it is. */
export function rows(code: string, lang = ''): string[] {
  if (code.includes('\n')) return code.split('\n');
  if (!SHELL.has(lang)) return [code];
  // (a `\` at the end of a row that is no more)
  const text = code.replace(/(^|\s)\\(?=\s)/g, '$1').replace(/\s+/g, ' ').trim(); const t = [...text.matchAll(TOKEN)]; const w = t.map((m) => m[0]);
  const first = w[0] ?? ''; if (w.join(' ') !== text || !(known(first) || first === 'dir' || /^(?:\$|#|\.\/|\/|\w+=)/.test(first)) || w.some((x) => /^(?:for|while|until|case|if|function|do|then)$/.test(x) || x.startsWith('<<'))) return [code];
  const out: string[] = []; let from = 0; let cmd: string[] = []; let note = false; let piped = false;
  const row = (i: number) => { const s = text.slice(from, t[i]?.index).trim(); if (s && s !== '$') out.push(s.replace(/^\$ /, '')); from = t[i]?.index ?? text.length; cmd = []; note = piped = false; };
  for (const [i, x] of w.entries()) {
    const prev = w[i - 1] ?? '';
    if (i && (note ? x.startsWith('#') || surely(x, w[i + 1]) : /^#!/.test(first) && out.length === 0 && i > 0 && !/^#!|env$/.test(prev) ? true : begins(x, w[i + 1], prev, cmd))) row(i);
    if (x.startsWith('#') && !x.startsWith('#!')) { note = true; cmd = [x]; continue; }
    if (note) continue;
    if (/^(?:\||\|\||&&|&|;)$/.test(x) || /[^\\];$/.test(x)) { cmd = []; piped = false; continue; }
    // (what comes before the command: "sudo -u postgres", "FOO=1", "timeout 10")
    if (!cmd.length && (BEFORE.has(x) || x === '$' || /^\w+=/.test(x) || (i > 0 && (/^(?:-|\d)/.test(x) || /^-[ugnp]$/.test(prev))))) { piped ||= x === 'xargs'; continue; }
    cmd.push(x);
    // (what "xargs" gives it is not seen)
    if (piped && cmd.length === 1) cmd.push('…');
  }
  row(w.length);
  return out;
}

// ---- for the feed ----

/** The text with its blocks as blocks of Markdown. (A point left after a block is no paragraph.) */
export function forEyes(text: string): string {
  const all = parts(text); if (all.every((p) => p.code === undefined)) return text;
  return all.map((p) => (p.code !== undefined ? p.code && `\`\`\`${p.lang}\n${rows(p.code, p.lang).join('\n')}\n\`\`\`` : /[\p{L}\p{N}]/u.test(text.slice(p.from, p.to)) ? text.slice(p.from, p.to).trim() : '')).filter(Boolean).join('\n\n') || text;
}
/** Code whose rows are its syntax has come in one: what is on the screen is not what was written, and only its author can put it right. */
export const inOneRow = (text: string) => parts(text).some((p) => /^(?:python|py|yaml|yml|makefile)$/.test(p.lang ?? '') && !p.code!.includes('\n') && (p.code!.length > 60 || /:\s+\S/.test(p.code!.replace(/"[^"]*"|'[^']*'/g, ''))));
/** How far the text is shown when `said` characters of it have been said: by whole words, and a word marked as code or as bold is whole with its marks. A
 *  block is not said: it is there with the words before it. */
export function reached(text: string, said: number): number {
  for (const p of parts(text)) {
    if (p.code !== undefined) continue;
    const len = p.to - p.from; if (said >= len) { said -= len; continue; }
    let n = p.from + said; while (n > p.from && !/\s/.test(text[n])) n--;
    for (const m of text.slice(p.from, p.to).matchAll(/`[^`]+`|\*\*[^*]+\*\*/g)) { const a = p.from + m.index; if (n > a && n < a + m[0].length) n = a + m[0].length; }
    return n;
  }
  return text.length;
}
