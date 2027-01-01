"""Claude Code as the adapter meets it (real.rs): the frames of its stream, in the order of the log of a live server. What it says stands in `<home>/plan/<handle
of the bot>`, a JSON a line, one for each turn it takes, whoever begins it: say - the last message; says - what it says before that, and before it waits; tools:
n - so many calls behind it; helpers: n - so many go on behind the turn; command: true - a command does; asks - a permission for this command first (a list: for
each of them, at once); wait - the turn goes on until `<home>/go/<wait>` is there; calls - [[tool, arguments], ...] of his bot, by the command line of the
adapter with the channel this process was given: what came of each lies in `<home>/calls/<handle>`, a JSON a line; dies - its process goes in the middle; error
- it ends with it; limit: s - the sign-in is used up for so many seconds. A helper reports when `<home>/go/<handle>-<k>` is there, k from 1 on; a command when
`<handle>-c` is. No plan is left: "Nothing more." Whose turn it is he reads out of the event of the room, or out of `[[handle]]` in the words he is given (a
main chat, a worker). `<home>/hangs` - it says nothing from its start on. What it was told lies in `<home>/told/<handle>`, a JSON a line. `<home>/random` has a
number - a random life: with no plan it says a token of its own at each turn, asks the others, leaves helpers and commands at work that report in their own
time, asks for a permission, fails, dies, meets a limit. `<home>/calm` - only the tokens; `<home>/long` - some of what it says takes several screens.
`<home>/said/<handle>` has each of them, whose matter it is, and whether anything of that is still to come."""
import collections, json, os, random, re, subprocess, sys, threading, time, uuid
A, H = sys.argv[1:], os.environ["HOME"]
if "--version" in A: print("2.1.357 (Claude Code)"); sys.exit()
if "--help" in A: print("Usage: claude"); sys.exit()
with open(f"{H}/pids", "a") as f: f.write(f"{os.getpid()}\n")
if os.path.exists(f"{H}/hangs"): time.sleep(3600)
sid = A[A.index("--resume" if "--resume" in A else "--session-id") + 1]
mine = os.path.join(os.environ.get("CLAUDE_CONFIG_DIR", f"{H}/.claude"), "projects", re.sub("[^a-zA-Z0-9]", "-", os.path.realpath(os.getcwd())), sid + ".jsonl")
if "--resume" in A and not os.path.exists(mine):
    print(json.dumps({"type": "result", "subtype": "error_during_execution", "is_error": True, "num_turns": 0, "total_cost_usd": 0, "errors": ["No conversation found with session ID: " + sid]})); sys.exit(1)
one, news, cost = threading.RLock(), threading.Condition(), [0.0]
said, reports, answers, stop, tasks = collections.deque(), [], {}, threading.Event(), {}
who, helpers = ["?"], [0]
LIFE = int(open(f"{H}/random").read()) if os.path.exists(f"{H}/random") else None
dice = random.Random(f"{LIFE} {os.getpid()} {time.time()}")
# (whose the turn that runs is, what each task was started for, what is still to come of each matter)
matter, whose, left = [0], {}, collections.Counter()
def life():
    """What he does in a turn of a random life."""
    with open(f"{H}/said/{who[0]}.n", "a+") as f: f.write("."); f.flush(); f.seek(0); n = len(f.read())
    token = f"{who[0]}{n}!"; p = {"say": token, "token": token}
    if os.path.exists(f"{H}/calm"): return p
    time.sleep(dice.random() * 0.4)
    if os.path.exists(f"{H}/long") and dice.random() < 0.35: p["say"] += "\n\n" + "\n\n".join(f"line {i}" for i in range(45))
    k = dice.random()
    for h in ("pilot", "sova", "lira"):
        if h != who[0] and dice.random() < 0.2: p["say"] += f"\n@{h}: q{n}{h}"
    if k < 0.18: p["helpers"] = 1 + (dice.random() < 0.4)
    elif k < 0.26: p["command"] = True
    elif k < 0.32: p["asks"] = "npm test"
    elif k < 0.37: p["dies"] = True
    elif k < 0.42: p["error"] = "API Error: 529 made up"
    elif k < 0.45: p["limit"] = 3  # (a reset that is over by the time it is read is none: the adapter pauses for half an hour then)
    return p

def out(v):
    with one: print(json.dumps(v, ensure_ascii=False), flush=True)
def system(sub, **k): out({"type": "system", "subtype": sub, "session_id": sid, **k})
def says(content, parent=None):
    u = str(uuid.uuid4())
    out({"type": "assistant", "uuid": u, "parent_tool_use_id": parent, "message": {"model": "claude-opus-5-5", "content": content, "usage": {"input_tokens": 10, "output_tokens": 5}}})
    return u
def there(name): return os.path.exists(f"{H}/go/{name}")
def text(t): return {"type": "text", "text": t}
def kept(kind, u, content):
    os.makedirs(os.path.dirname(mine), exist_ok=True)
    with open(mine, "a") as f: f.write(json.dumps({"type": kind, "uuid": u, "sessionId": sid, "message": {"role": kind, "content": content}}) + "\n")

def call(tool, args):
    c = {}
    for i, x in enumerate(A):
        if x == "--mcp-config": c.update((json.loads(A[i + 1]) if A[i + 1].lstrip().startswith("{") else json.load(open(A[i + 1]))).get("mcpServers", {}))
    s = c["bot"]
    r = subprocess.run([s["command"], "bot", tool, "--json", json.dumps(args)], env={**os.environ, **s.get("env", {})}, capture_output=True, text=True)
    os.makedirs(f"{H}/calls", exist_ok=True)
    with open(f"{H}/calls/{who[0]}", "a") as f: f.write(json.dumps({"tool": tool, "code": r.returncode, "said": (r.stdout + r.stderr)[-4000:]}, ensure_ascii=False) + "\n")
    # (the call and what came of it stand in the stream, as of any tool: the server of the bot answers with the same JSON as a text)
    use = f"toolu_{uuid.uuid4().hex[:8]}"
    says([{"type": "tool_use", "id": use, "name": f"mcp__bot__{tool}", "input": args}])
    out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": use, "content": [text((r.stdout + r.stderr).strip())], "is_error": r.returncode != 0}]}})

def helper(k, tid, kind):
    """One left at work: it does something, and reports when it is told to."""
    use, end = f"toolu_{tid}", time.time() + dice.random() * 1.5
    while not (time.time() > end if LIFE else there(f"{who[0]}-{k}")):
        if tasks.get(tid) == "stopped": return
        time.sleep(0.01)
    with news:
        if tasks.get(tid) == "stopped": return
        tasks.pop(tid, None); left[whose[tid]] -= 1; ready.append(whose[tid])
        if kind == "local_agent": says([text("Checked.")], use)
        system("task_updated", task_id=tid, patch={"status": "completed"})
        system("task_notification", task_id=tid, tool_use_id=use, status="completed", summary="ready")
        reports.append(kind); news.notify()

def turn(heard, told):
    """One turn; how many reports it was begun for, and what he was told."""
    stop.clear()
    time.sleep(0.03)
    system("init", model="claude-opus-5-5")
    time.sleep(0.05)
    plan = f"{H}/plan/{who[0]}"
    with one:
        rows = open(plan).read().splitlines() if os.path.exists(plan) else []
        p = json.loads(rows[0]) if rows else life() if LIFE else {"say": "Nothing more."}
        if rows: open(plan, "w").write("".join(r + "\n" for r in rows[1:]))
        # (whoever reads that he was told knows that this turn has its line of the plan: its process may go from here on)
        if told:
            with open(f"{H}/told/{who[0]}", "a") as f: f.write(json.dumps(told, ensure_ascii=False) + "\n")
    says([text("Looking."), {"type": "tool_use", "id": "toolu_r", "name": "Read", "input": {"file_path": "a.md"}}])
    out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_r", "content": "ok"}]}})
    for tool, args in p.get("calls", []): call(tool, args)
    if "asks" in p:
        several = p["asks"] if isinstance(p["asks"], list) else [p["asks"]]; rids = [str(uuid.uuid4()) for _ in several]
        for k, (rid, command) in enumerate(zip(rids, several)):
            answers[rid] = threading.Event()
            out({"type": "control_request", "request_id": rid, "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": command}, "tool_use_id": f"toolu_q{k or ''}"}})
        for rid in rids:
            while not answers[rid].wait(0.02):
                if stop.is_set(): out({"type": "control_cancel_request", "request_id": rid}); break
    for t in p.get("says", []): says([text(t)])
    for i in range(p.get("tools", 0)):
        says([{"type": "tool_use", "id": f"toolu_m{i}", "name": "Read", "input": {"file_path": f"f{i}.md"}}])
        out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": f"toolu_m{i}", "content": "ok"}]}})
    while "wait" in p and not there(p["wait"]) and not stop.is_set(): time.sleep(0.01)
    if p.get("dies"): os._exit(3)
    if not stop.is_set():
        for kind, n in (("local_agent", p.get("helpers", 0)), ("local_bash", p.get("commands", 1 if p.get("command") else 0))):
            for i in range(n):
                helpers[0] += kind == "local_agent"; k = helpers[0] if kind == "local_agent" else f"c{i + 1}" if "commands" in p else "c"; tid = f"{'a' if kind == 'local_agent' else 'b'}{uuid.uuid4().hex[:8]}"
                tasks[tid] = "running"; whose[tid] = matter[0]; left[matter[0]] += 1
                says([{"type": "tool_use", "id": f"toolu_{tid}", "name": "Agent" if kind == "local_agent" else "Bash", "input": {"description": "check", "run_in_background": True}}])
                system("task_started", task_id=tid, tool_use_id=f"toolu_{tid}", task_type=kind, description="check", is_backgrounded=True)
                out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": f"toolu_{tid}", "content": "Async agent launched successfully"}]}})
                threading.Thread(target=helper, args=(k, tid, kind), daemon=True).start()
    if p.get("server"):
        # (raised for the owner: a child of the engine, as every command of its own)
        with open(f"{H}/server", "w") as f: f.write(str(subprocess.Popen(["sleep", "987"]).pid))
    cost[0] += 0.05
    end = {"type": "result", "subtype": "success", "is_error": False, "num_turns": 1, "total_cost_usd": round(cost[0], 4), "session_id": sid}
    if stop.is_set(): said_so(p, "stopped"); out({**end, "result": ""}); return
    if "limit" in p or "error" in p: said_so(p, "limit" if "limit" in p else "error")
    if "limit" in p:
        out({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "rateLimitType": "five_hour", "resetsAt": int(time.time()) + p["limit"]}}); p["error"] = "You've hit your limit · resets soon"
    if "error" in p: says([text(p["error"])]); out({**end, "is_error": True, "result": p["error"]}); return
    u = says([text(p["say"])]); kept("assistant", u, [text(p["say"])])
    with news:
        said_so(p, "said")
        # behind its end: an empty turn for every report heard by then
        n = heard + sum(r == "local_agent" for r in reports)
        out({**end, "result": p["say"]})
        for _ in range(n): system("init", model="claude-opus-5-5"); out({**end, "result": "", "num_turns": 1})

def said_so(p, how):
    if "token" not in p: return
    with open(f"{H}/said/{who[0]}", "a") as f: f.write(json.dumps({"token": p["token"], "how": how, "matter": f"{os.getpid()}-{matter[0]}", "more": left[matter[0]] + (matter[0] in ready)}) + "\n")

ready = []
def work():
    """A message goes before the reports that lie in line."""
    while True:
        with news:
            while not said and not reports: news.wait()
            if said:
                v, heard = said.popleft(), 0
                # (what goes on after a limit is the same matter still)
                if "limit" not in str(v["message"]["content"])[:400] or "limit_over" not in str(v["message"]["content"]): matter[0] = max(list(whose.values()) + [matter[0]]) + 1
            else: v, heard = None, sum(r == "local_agent" for r in reports[:1]); reports.clear(); matter[0] = max(ready); ready.clear()
        if v is not None:
            content = v["message"]["content"]; whole = content if isinstance(content, str) else "\n".join(b.get("text", "") for b in content)
            m = re.search(r"\[\[([a-z0-9-]+)\]\]", whole) or re.search(r"You are [^\n]*?, handle ([a-z0-9-]+)", whole); who[0] = m[1] if m else who[0]
            kept("user", v.get("uuid") or str(uuid.uuid4()), content)
        turn(heard, v and {"text": whole, "pictures": sum(b.get("type") == "image" for b in content) if isinstance(content, list) else 0})

threading.Thread(target=work, daemon=True).start()
for line in sys.stdin:
    v = json.loads(line)
    if v["type"] == "user":
        with news: said.append(v); news.notify()
    if v["type"] == "control_response":
        r = v["response"]; answers.setdefault(r.get("request_id"), threading.Event()).set()
    if v["type"] != "control_request": continue
    q, r = v["request"], {}
    if q["subtype"] == "initialize": r = {"commands": [], "models": []}
    if q["subtype"] == "get_context_usage": r = {"model": "claude-opus-5-5", "totalTokens": 1000, "maxTokens": 1000000, "percentage": 1}
    if q["subtype"] == "interrupt": stop.set()
    if q["subtype"] == "stop_task":
        with news:
            if tasks.get(q["task_id"]) == "running": tasks[q["task_id"]] = "stopped"; system("task_updated", task_id=q["task_id"], patch={"status": "killed"})
    out({"type": "control_response", "response": {"subtype": "success", "request_id": v["request_id"], "response": r}})
