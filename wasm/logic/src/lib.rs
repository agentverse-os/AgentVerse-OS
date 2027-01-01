//! logic.wasm — the logic the app shares with the services: the code of `shared/` behind three exports. No wasm-bindgen: the
//! app's side is a page of TypeScript (agents/ui/src/lib/logic.svelte.ts).
//!
//! The contract. A request and an answer are JSON, UTF-8. The app asks for `alloc(len)` bytes, writes the request there
//! and calls `call(ptr, len)`; the answer comes back as a pointer to `[length: u32, little-endian][that many bytes]`.
//! The app frees both: `dealloc(request, len)` and `dealloc(answer, 4 + length)`. A request always gets an answer — an
//! unknown or malformed one gets `{"error": "…"}`; the module has no state between calls.
//!
//! Requests:
//! - `{"op":"version"}` → `{"version":"0.1.0","ops":["cron"]}`
//! - `{"op":"cron","expr":"0 3 * * *","from":<unix seconds>,"count":<0..=10>,"offsets":[[<from unix>,<minutes ahead of UTC>],…]}`
//!   → `{"valid":false}` or `{"valid":true,"form":{"kind":"daily","hour":3,"minute":0},"next":[<unix>,…]}`:
//!   whether the expression is a schedule, the form it is named by, and its next firing minutes on a clock that runs by
//!   the table of offsets (the owner's zone, as the service sent it with the list of routines).
use cloudos_shared::cron::{self, Cron, Offsets};
use serde_json::{json, Map, Value};

/// How many firing minutes ahead one request may ask for.
const MAX_COUNT: u64 = 10;
/// A zone changes its clocks a few times a year; a table longer than this is not a zone's.
const MAX_OFFSETS: usize = 64;

/// The answer to a request, both JSON.
pub fn answer(request: &[u8]) -> Vec<u8> {
    let out = match serde_json::from_slice::<Value>(request) {
        Ok(v) => match v.get("op").and_then(Value::as_str) {
            Some("cron") => cron_op(&v),
            Some("version") => json!({ "version": env!("CARGO_PKG_VERSION"), "ops": ["cron"] }),
            Some(op) => json!({ "error": format!("unknown op: {op}") }),
            None => json!({ "error": "no op" }),
        },
        Err(e) => json!({ "error": format!("bad request: {e}") }),
    };
    serde_json::to_vec(&out).unwrap_or_else(|_| br#"{"error":"encode"}"#.to_vec())
}

fn cron_op(v: &Value) -> Value {
    let Some(expr) = v.get("expr").and_then(Value::as_str) else { return json!({ "error": "cron: no expr" }) };
    let Some(c) = Cron::parse(expr) else { return json!({ "valid": false }) };
    let count = v.get("count").and_then(Value::as_u64).unwrap_or(0).min(MAX_COUNT) as usize;
    let mut table: Vec<(i64, i32)> = v.get("offsets").and_then(Value::as_array).map(|a| a.iter().take(MAX_OFFSETS).filter_map(|p| Some((p.get(0)?.as_i64()?, i32::try_from(p.get(1)?.as_i64()?).ok()?))).collect()).unwrap_or_default();
    table.sort_by_key(|(from, _)| *from);
    let offsets = Offsets(table);
    let next = match (count, v.get("from").and_then(Value::as_i64)) {
        (0, _) => Vec::new(),
        (_, Some(from)) => c.upcoming(from, count, |t| offsets.wall(t)),
        (_, None) => return json!({ "error": "cron: no from" }),
    };
    json!({ "valid": true, "form": form_json(cron::form(expr)), "next": next })
}

/// A schedule's form as the app reads it: `{"kind": …}` with the form's numbers by their names — the spelling of
/// `shared`, the same the service writes into the list of routines.
pub fn form_json(f: cron::Form) -> Value {
    let (kind, fields) = f.fields();
    let mut m = Map::new();
    m.insert("kind".into(), json!(kind));
    for (name, n) in fields { m.insert(name.into(), json!(n)); }
    Value::Object(m)
}

// ---------- the module's exports ----------

/// `len` bytes of the module's memory for the app to write a request into.
#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len);
    let p = v.as_mut_ptr();
    core::mem::forget(v);
    p
}

/// Give back what `alloc` or `call` returned.
///
/// # Safety
/// `ptr` and `len` are those of one `alloc(len)`, or an answer of `call` with `len` = 4 + its length; each is given
/// back once.
#[no_mangle]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() { return; }
    drop(Vec::from_raw_parts(ptr, 0, len));
}

/// Answer the request written at `ptr`: a pointer to `[length: u32 LE][bytes]`.
///
/// # Safety
/// `ptr` points at `len` readable bytes (a block of `alloc(len)` the app has filled).
#[no_mangle]
pub unsafe extern "C" fn call(ptr: *const u8, len: usize) -> *mut u8 {
    let request: &[u8] = if ptr.is_null() || len == 0 { &[] } else { core::slice::from_raw_parts(ptr, len) };
    let body = answer(request);
    let mut framed = Vec::with_capacity(4 + body.len());
    framed.extend_from_slice(&(body.len() as u32).to_le_bytes());
    framed.extend_from_slice(&body);
    // capacity equals length (reserved exactly, filled exactly): `dealloc(ptr, 4 + length)` frees what was allocated
    debug_assert_eq!(framed.capacity(), framed.len());
    let p = framed.as_mut_ptr();
    core::mem::forget(framed);
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ask(v: Value) -> Value { serde_json::from_slice(&answer(v.to_string().as_bytes())).unwrap() }

    #[test]
    fn cron_requests() {
        // 2026-09-28 12:00 UTC; Dubai is four hours ahead
        let from = 1_790_596_800i64;
        let r = ask(json!({ "op": "cron", "expr": "0 3 * * *", "from": from, "count": 3, "offsets": [[0, 240]] }));
        assert_eq!(r, json!({ "valid": true, "form": { "kind": "daily", "hour": 3, "minute": 0 }, "next": [from + 11 * 3600, from + 35 * 3600, from + 59 * 3600] }));
        assert_eq!(ask(json!({ "op": "cron", "expr": "0 25 * * *", "from": from, "count": 3 })), json!({ "valid": false }));
        assert_eq!(ask(json!({ "op": "cron", "expr": "", "from": from })), json!({ "valid": false }));
        // no table of offsets — the clock is UTC; no count — no firing minutes, and then `from` is not needed
        assert_eq!(ask(json!({ "op": "cron", "expr": "*/30 * * * *", "from": from, "count": 2 }))["next"], json!([from + 1800, from + 3600]));
        assert_eq!(ask(json!({ "op": "cron", "expr": "15 * * * *" })), json!({ "valid": true, "form": { "kind": "hourly", "minute": 15 }, "next": [] }));
        assert_eq!(ask(json!({ "op": "cron", "expr": "5 4 1 * *", "from": from }))["form"], json!({ "kind": "other" }));
        // a schedule that never fires is a schedule: valid, nothing ahead
        assert_eq!(ask(json!({ "op": "cron", "expr": "0 0 30 2 *", "from": from, "count": 3 })), json!({ "valid": true, "form": { "kind": "other" }, "next": [] }));
        // the count has a ceiling; a table out of order is put in order; rubbish in it is skipped
        assert_eq!(ask(json!({ "op": "cron", "expr": "* * * * *", "from": from, "count": 1000 }))["next"].as_array().unwrap().len(), 10);
        let berlin = json!([[1_792_890_000i64, 60], [1_790_000_000i64, 120], ["x", 1], [1], null]);   // 2026-10-25 01:00 UTC the clocks go back
        assert_eq!(ask(json!({ "op": "cron", "expr": "0 3 * * *", "from": 1_792_843_200i64, "count": 1, "offsets": berlin }))["next"], json!([1_792_893_600i64]), "three o'clock after the change is 02:00 UTC");
    }

    #[test]
    fn malformed_requests_are_answered() {
        assert!(ask(json!({ "op": "nope" }))["error"].as_str().unwrap().contains("unknown op"));
        assert_eq!(ask(json!({}))["error"], "no op");
        assert_eq!(ask(json!({ "op": "cron" }))["error"], "cron: no expr");
        assert_eq!(ask(json!({ "op": "cron", "expr": "0 3 * * *", "count": 1 }))["error"], "cron: no from");
        for raw in [&b""[..], b"{", b"\xff\xfe", b"[]", b"null", b"\"cron\""] {
            let v: Value = serde_json::from_slice(&answer(raw)).unwrap();
            assert!(v.get("error").is_some(), "{raw:?} → {v}");
        }
        assert_eq!(ask(json!({ "op": "version" }))["ops"], json!(["cron"]));
    }

    #[test]
    fn the_exports_frame_an_answer() {
        let req = br#"{"op":"version"}"#;
        unsafe {
            let p = alloc(req.len());
            core::ptr::copy_nonoverlapping(req.as_ptr(), p, req.len());
            let a = call(p, req.len());
            dealloc(p, req.len());
            let n = u32::from_le_bytes([*a, *a.add(1), *a.add(2), *a.add(3)]) as usize;
            let body = core::slice::from_raw_parts(a.add(4), n).to_vec();
            dealloc(a, 4 + n);
            assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["version"], env!("CARGO_PKG_VERSION"));
            // an empty request and a null one are answered too; a block of nothing is given back without harm
            let e = call(core::ptr::null(), 0);
            let n = u32::from_le_bytes([*e, *e.add(1), *e.add(2), *e.add(3)]) as usize;
            assert!(core::str::from_utf8(core::slice::from_raw_parts(e.add(4), n)).unwrap().contains("error"));
            dealloc(e, 4 + n);
            let z = alloc(0); dealloc(z, 0); dealloc(core::ptr::null_mut(), 0);
        }
    }
}
