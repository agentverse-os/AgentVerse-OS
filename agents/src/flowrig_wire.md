# The examples of the format between the service and the page , for `flowrig.rs`: every answer has these fields, of these kinds, and what the page sends is taken.

```json Graph
{ "v": 1, "placed": false,
  "steps": [
    { "id": "s1", "kind": "start", "name": "", "how": "schedule", "cron": "0 3 * * *", "event": "", "contains": "" },
    { "id": "s2", "kind": "agent", "name": "Run the tests", "engine": "claude", "model": "claude-sonnet-5-5", "effort": "", "account": "", "mode": "auto",
      "task": "Run the whole test suite. Change nothing. Say how many tests passed and how many failed, and name every failed test with its reason in one line." },
    { "id": "s3", "kind": "condition", "name": "Did all pass?", "by": "agent", "question": "Did all tests pass?", "words": [], "has": true },
    { "id": "s4", "kind": "send", "name": "", "to": "channel", "channel": "ch_5d2e8f104a7b", "text": "The tests passed", "with_answer": false },
    { "id": "s5", "kind": "agent", "name": "Repair", "engine": "codex", "model": "gpt-6.2-sol", "effort": "high", "account": "codex-1a2b3c4d", "mode": "ask",
      "task": "Repair what failed. Do not commit. Say what you changed and why." },
    { "id": "s6", "kind": "ask", "name": "", "question": "Make the changes?" },
    { "id": "s7", "kind": "agent", "name": "Commit", "engine": "claude", "model": "", "effort": "", "account": "", "mode": "auto",
      "task": "Commit the changes in the working tree with a short message that says what was repaired." }
  ],
  "arrows": [
    { "from": "s1", "to": "s2", "exit": "" }, { "from": "s2", "to": "s3", "exit": "" },
    { "from": "s3", "to": "s4", "exit": "yes" }, { "from": "s3", "to": "s5", "exit": "no" },
    { "from": "s5", "to": "s6", "exit": "" }, { "from": "s6", "to": "s7", "exit": "" }
  ] }
```

```json RunOpen
{ "run": { "n": 14, "rev": 12, "how": "schedule", "what": null, "state": "waiting", "why": "ask", "error": "", "step": { "id": "s6", "name": "", "kind": "ask" }, "open": true,
    "started_at": 1798423200, "since": 1798424643, "worked_s": 1129, "cost_usd": 0.4291, "approx": true, "unpriced": true },
  "graph": GRAPH,
  "steps": [
    { "id": "s1", "state": "done", "why": "", "error": "", "attempt": 1, "since": 1798423200, "next_at": null, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false, "exit": "", "chat": "", "preview": "", "can": [], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null },
    { "id": "s2", "state": "done", "why": "", "error": "", "attempt": 1, "since": 1798423573, "next_at": null, "worked_s": 367, "cost_usd": 0.3104, "approx": false, "unpriced": false, "exit": "", "chat": "3b1f6c0e-52a7-4d19-9c4e-7f0a2b6d8e11",
      "preview": "212 passed, 2 failed.\n- report_timezone: expects UTC, gets local time\n- export_order: rows come in another order", "can": [], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null },
    { "id": "s3", "state": "done", "why": "", "error": "", "attempt": 1, "since": 1798423573, "next_at": null, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false, "exit": "no", "chat": "3b1f6c0e-52a7-4d19-9c4e-7f0a2b6d8e11", "preview": "", "can": [], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null },
    { "id": "s4", "state": "skipped", "why": "", "error": "", "attempt": 1, "since": 1798423573, "next_at": null, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false, "exit": "", "chat": "", "preview": "", "can": [], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null },
    { "id": "s5", "state": "done", "why": "", "error": "", "attempt": 2, "since": 1798424642, "next_at": null, "worked_s": 640, "cost_usd": 0.1187, "approx": true, "unpriced": true, "exit": "", "chat": "a40c7d92-1e6b-4f38-8d55-0c9e3f7a6b24",
      "preview": "Repaired both tests: the report now formats in UTC, the export sorts by id. Three files changed. All 214 tests pass.", "can": [], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null },
    { "id": "s6", "state": "waiting", "why": "ask", "error": "", "attempt": 1, "since": 1798424643, "next_at": null, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false, "exit": "", "chat": "", "preview": "", "can": ["allow", "return"], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null }
  ], "circles": [] }
```

```json CircleGraph
{ "v": 2, "placed": false,
  "steps": [
    { "id": "s1", "kind": "start", "how": "manual" }, { "id": "s2", "kind": "agent", "name": "Run the tests", "engine": "claude", "mode": "auto", "task": "Run the whole test suite." },
    { "id": "s3", "kind": "condition", "name": "Did all pass?", "by": "agent", "question": "Did all tests pass?" }, { "id": "s4", "kind": "agent", "name": "Repair", "engine": "claude", "mode": "auto", "task": "Repair what failed." },
    { "id": "s5", "kind": "agent", "name": "Describe the release", "engine": "claude", "mode": "auto", "task": "Say what is new." } ],
  "arrows": [ { "from": "s1", "to": "s2", "exit": "" }, { "from": "s2", "to": "s3", "exit": "" }, { "from": "s3", "to": "s5", "exit": "yes" }, { "from": "s3", "to": "s4", "exit": "no" },
    { "from": "s4", "to": "s2", "exit": "", "max": 2, "then": "ask" } ] }
```

```json CircleRun
{ "run": { "n": 1, "rev": 1, "how": "manual", "what": null, "state": "waiting", "why": "rounds", "error": "", "step": { "id": "s4", "name": "Repair", "kind": "agent" }, "open": true,
    "started_at": 1798423200, "since": 1798424643, "worked_s": 1129, "cost_usd": 1.0, "approx": false, "unpriced": false },
  "graph": CIRCLE,
  "steps": [
    { "id": "s1", "state": "done", "why": "", "error": "", "attempt": 1, "since": 1798423200, "next_at": null, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false, "exit": "", "chat": "", "preview": "", "can": [], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null },
    { "id": "s2", "state": "done", "why": "", "error": "", "attempt": 1, "since": 1798423573, "next_at": null, "worked_s": 367, "cost_usd": 0.25, "approx": false, "unpriced": false, "exit": "", "chat": "3b1f6c0e-52a7-4d19-9c4e-7f0a2b6d8e11", "preview": "1 failed.", "can": [], "money": null, "round": 2, "lap": "2", "old": false, "laps": 2, "rounds": null },
    { "id": "s3", "state": "done", "why": "", "error": "", "attempt": 1, "since": 1798423573, "next_at": null, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false, "exit": "no", "chat": "3b1f6c0e-52a7-4d19-9c4e-7f0a2b6d8e11", "preview": "", "can": [], "money": null, "round": 2, "lap": "2", "old": false, "laps": 2, "rounds": null },
    { "id": "s4", "state": "waiting", "why": "rounds", "error": "", "attempt": 1, "since": 1798424643, "next_at": null, "worked_s": 640, "cost_usd": 0.25, "approx": false, "unpriced": false, "exit": "", "chat": "a40c7d92-1e6b-4f38-8d55-0c9e3f7a6b24", "preview": "Repaired it.", "can": ["rounds", "go"], "money": null, "round": 2, "lap": "2", "old": false, "laps": 2,
      "rounds": { "round": 2, "max": 2, "of": "rounds", "steps": 0, "add": 2 } }
  ], "circles": [{ "from": "s4", "to": "s2", "exit": "", "round": 2, "max": 2, "waits": true, "over": false }] }
```

```json FlowsList
{ "flows": [
    { "id": "fl_3f9a1c07be52", "workspace": "orbit-api", "dir": "apps/api", "name": "Nightly tests", "rev": 12,
      "start": { "how": "schedule", "cron": "0 3 * * *", "on": "", "gap": 0, "heard": null }, "hook": null,
      "enabled": true, "next_at": 1798509600, "limit_run_usd": 0, "limit_day_usd": 0, "problems": [], "runs": 14,
      "last": { "n": 14, "rev": 12, "how": "schedule", "what": null, "state": "waiting", "why": "ask", "error": "", "step": { "id": "s6", "name": "", "kind": "ask" }, "open": true,
        "started_at": 1798423200, "since": 1798424643, "worked_s": 1129, "cost_usd": 0.4291, "approx": true, "unpriced": true },
      "updated_at": 1798402530 },
    { "id": "fl_b81d40e6a9c3", "workspace": "lumen-web", "dir": "", "name": "Report with an approval", "rev": 1,
      "start": { "how": "schedule", "cron": "0 9 * * 1", "on": "", "gap": 0, "heard": null }, "hook": null,
      "enabled": false, "next_at": null, "limit_run_usd": 5, "limit_day_usd": 10, "problems": [{ "step": "s4", "name": "", "kind": "send", "code": "channel", "holds": "start" }], "runs": 0,
      "last": null, "updated_at": 1798439460 }
  ],
  "rights": { "claude": { "ask": "asks", "auto": "auto_mode" }, "codex": { "ask": "sandbox", "auto": "none" }, "antigravity": { "ask": "cannot", "auto": "none" },
    "pi": { "ask": "none", "auto": "none" }, "omp": { "ask": "asks", "auto": "asks" }, "dsh": { "ask": "asks", "auto": "asks" } },
  "now": 1798440000, "timezone": "Europe/Berlin", "utc_offsets": [[1798440000, 60], [1806195600, 120]] }
```

```json Flow
{ "id": "fl_3f9a1c07be52", "workspace": "orbit-api", "dir": "apps/api", "name": "Nightly tests", "rev": 12, "graph": GRAPH,
  "start": { "how": "schedule", "cron": "0 3 * * *", "on": "", "gap": 0, "heard": null }, "hook": null,
  "enabled": true, "next_at": 1798509600, "limit_run_usd": 0, "limit_day_usd": 0, "problems": [], "runs": 14,
  "last": { "n": 14, "rev": 12, "how": "schedule", "what": null, "state": "waiting", "why": "ask", "error": "", "step": { "id": "s6", "name": "", "kind": "ask" }, "open": true,
    "started_at": 1798423200, "since": 1798424643, "worked_s": 1129, "cost_usd": 0.4291, "approx": true, "unpriced": true },
  "updated_at": 1798402530 }
```

```json FlowRow
{ "id": "fl_3f9a1c07be52", "workspace": "orbit-api", "dir": "apps/api", "name": "Nightly tests", "rev": 13,
  "start": { "how": "schedule", "cron": "0 3 * * *", "on": "", "gap": 0, "heard": null }, "hook": null,
  "enabled": true, "next_at": 1798509600, "limit_run_usd": 5, "limit_day_usd": 10, "problems": [{ "step": "s4", "name": "", "kind": "send", "code": "channel_off", "holds": "" },
    { "step": "s5", "name": "Repair", "kind": "agent", "code": "price", "holds": "" }], "runs": 14,
  "last": { "n": 14, "rev": 12, "how": "schedule", "what": null, "state": "waiting", "why": "ask", "error": "", "step": { "id": "s6", "name": "", "kind": "ask" }, "open": true,
    "started_at": 1798423200, "since": 1798424643, "worked_s": 1129, "cost_usd": 0.4291, "approx": true, "unpriced": true },
  "updated_at": 1798440012 }
```

```json RunsList
{ "runs": [
  { "n": 14, "rev": 12, "how": "schedule", "what": null, "state": "waiting", "why": "ask", "error": "", "step": { "id": "s6", "name": "", "kind": "ask" }, "open": true, "started_at": 1798423200, "since": 1798424643, "worked_s": 1129, "cost_usd": 0.4291, "approx": true, "unpriced": true },
  { "n": 13, "rev": 11, "how": "schedule", "what": null, "state": "done", "why": "", "error": "", "step": null, "open": false, "started_at": 1798336800, "since": 1798337140, "worked_s": 334, "cost_usd": 0.2877, "approx": false, "unpriced": false },
  { "n": 12, "rev": 11, "how": "schedule", "what": null, "state": "skipped", "why": "workspace_stopped", "error": "", "step": null, "open": false, "started_at": 1798250400, "since": 1798250400, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false }
] }
```

```json StepOpen
{ "step": { "id": "s6", "state": "waiting", "why": "ask", "error": "", "attempt": 1, "since": 1798424643, "next_at": null, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false, "exit": "", "chat": "", "preview": "", "can": ["allow", "return"], "money": null, "round": 1, "lap": "", "old": false, "laps": 1, "rounds": null },
  "received": [{ "from": { "id": "s5", "name": "Repair", "kind": "agent" }, "text": "Repaired both tests: the report now formats in UTC, the export sorts by id. Three files changed. All 214 tests pass.", "cut": 0 }],
  "remark": "", "answer": { "text": "", "cut": 0 }, "before": [] }
```

```json FlowFrame
{ "kind": "flow", "flow": "fl_3f9a1c07be52", "rev": 12, "run": 14 }
```

```json FlowCard
{ "key": "fl_3f9a1c07be52:14:s6:1798424643", "project": "orbit-api", "flow": "fl_3f9a1c07be52", "name": "Nightly tests", "run": 14, "step": { "id": "s6", "name": "", "kind": "ask" },
  "state": "waiting", "why": "ask", "error": "", "question": "Make the changes?", "preview": "Repaired both tests: the report now formats in UTC, the export sorts by id. Three files changed. All 214 tests pass.", "whole": true, "since": 1798424643, "can": ["allow", "return"], "money": null, "rounds": null }
```

```json Push
{ "kind": "flow_ask", "title": "Nightly tests: waiting for you", "body": "Make the changes?", "tag": "flow-fl_3f9a1c07be52-14-s6", "renotify": true,
  "flow": "fl_3f9a1c07be52", "run": 14, "step": "s6", "url": "/agents/?section=bots&flow=fl_3f9a1c07be52&run=14&step=s6" }
```

```json NewFlow
{ "name": "Workflow 3", "workspace": "orbit-api", "dir": "", "graph": { "v": 1, "placed": false,
  "steps": [{ "id": "s8k2m4q9x", "kind": "start", "how": "manual" }, { "id": "s3v7t1n6b", "kind": "agent", "engine": "claude", "mode": "ask", "task": "" }],
  "arrows": [{ "from": "s8k2m4q9x", "to": "s3v7t1n6b", "exit": "" }] } }
```

```json SaveFlow
{ "rev": 12, "graph": GRAPH, "enabled": true, "limit_run_usd": 5, "limit_day_usd": 10 }
```

```json Answer
{ "do": "return", "since": 1798424643, "text": "Leave the field in the report as it was, fix the test alone." }
```

```json Answer
{ "do": "more", "since": 1798424643, "usd": 5 }
```

```json Refusal
{ "error": "Too long: 20000 characters at most", "why": "too_long", "field": "task", "step": "s5", "max": 20000 }
```

```json Refusal
{ "error": "It cannot be started: the step “Repair” has no task. Write what to do", "why": "problems", "problems": [{ "step": "s5", "name": "Repair", "kind": "agent", "code": "task", "holds": "start" }] }
```

```json Refusal
{ "error": "Run 14 is waiting for you. Answer it or stop it", "why": "waiting", "n": 14 }
```

```json ChatMark
{ "flow": "fl_3f9a1c07be52", "run": 14, "step": "s5" }
```

```json EventRun
{ "n": 15, "rev": 12, "how": "event", "what": { "on": "commit", "branch": "main", "commit": "a1b2c3d", "author": "Mara", "subject": "Export: the zone of the report", "more": 2 }, "state": "working", "why": "", "error": "", "step": { "id": "s2", "name": "s2", "kind": "agent" }, "open": true,
  "started_at": 1798423200, "since": 1798423200, "worked_s": 0, "cost_usd": 0, "approx": false, "unpriced": false }
```

```json EventStart
{ "how": "event", "cron": "", "on": "commit", "gap": 10,
  "heard": { "started_at": 1798423200, "run": 15, "by": { "on": "commit", "branch": "main", "commit": "a1b2c3d", "author": "Mara", "subject": "Export: the zone of the report", "more": 2 },
    "at": 1798424520, "what": { "on": "commit", "branch": "main", "commit": "b2c3d4e", "author": "Mara", "subject": "Export: tests", "more": 0 }, "why": "running", "next_at": 1798425120, "look": "" } }
```

```json ChatStart
{ "how": "event", "cron": "", "on": "chat", "gap": 10,
  "heard": { "started_at": 1798423200, "run": 15, "by": { "on": "chat", "chat": "3b1f6c0e-52a7-4d19-9c4e-7f0a2b6d8e11", "title": "Export", "more": 0 }, "at": 1798424520, "what": { "on": "chat", "chat": "3b1f6c0e-52a7-4d19-9c4e-7f0a2b6d8e11", "title": "Export", "more": 1 }, "why": "often", "next_at": 1798425120, "look": "" } }
```

```json HookStart
{ "how": "webhook", "cron": "", "on": "", "gap": 0, "heard": { "started_at": 1798423200, "run": 16, "by": null, "at": 1798424520, "what": null, "why": "full", "next_at": null, "look": "" } }
```

```json Hook
{ "token": "rt_0123456789abcdef0123456789abcdef", "signed": true }
```

```json HookKey
{ "signing_key": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef" }
```
