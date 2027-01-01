//! What a turn costs when its engine names no price: its tokens by the price table. Claude Code prices its own turns;
//! Codex, the ACP engines (pi, Oh My Pi) and Antigravity report tokens alone, and a budget that adds up prices would
//! never stop them. The service estimates the runs of its schedule agents this way (`agents/src/steprun.rs`), the
//! workspace adapter — the turns of a workspace's bot (`agentd/src/bots.rs`): one arithmetic for both, and one rule for
//! which row of the table a model's name leads to.
//!
//! Numbers in, a number out. Whose tokens these are, where the table is kept and how either is spelled in JSON is the
//! caller's.

/// The tokens of a turn — or of a whole conversation — by the four kinds a price table prices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens { pub input: u64, pub output: u64, pub cache_read: u64, pub cache_write: u64 }

impl Tokens {
    /// Whether there is anything to price.
    pub fn any(&self) -> bool { self.input > 0 || self.output > 0 || self.cache_read > 0 || self.cache_write > 0 }
    /// One more turn of the same model.
    pub fn add(&mut self, t: &Tokens) {
        self.input = self.input.saturating_add(t.input); self.output = self.output.saturating_add(t.output);
        self.cache_read = self.cache_read.saturating_add(t.cache_read); self.cache_write = self.cache_write.saturating_add(t.cache_write);
    }
}

/// A model's row of the price table: dollars per million tokens of each kind.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Price { pub input: f64, pub output: f64, pub cache_read: f64, pub cache_write: f64 }

impl Price {
    /// Whether the four numbers can be prices at all: finite and not negative. A row of zeroes is a price — the owner's
    /// word that the model is paid for otherwise (a subscription).
    pub fn valid(&self) -> bool { [self.input, self.output, self.cache_read, self.cache_write].iter().all(|x| x.is_finite() && *x >= 0.0) }
}

/// The estimate, in dollars: the tokens of every kind by the price of that kind.
pub fn estimate(t: &Tokens, p: &Price) -> f64 {
    (t.input as f64 * p.input + t.output as f64 * p.output + t.cache_read as f64 * p.cache_read + t.cache_write as f64 * p.cache_write) / 1e6
}

/// A model's id without what a client or a route appends to it: `[1m]` (Claude Code's mark of the 1M window — the same
/// model at the same price) and `:batch`.
pub fn base_id(id: &str) -> String {
    let mut s = id.trim().to_string();
    for suf in ["[1m]", ":batch"] { if let Some(k) = s.strip_suffix(suf) { s = k.to_string(); } }
    s
}

/// How many leading `name/` parts of a model's id `price_keys` tries the id without.
const PREFIXES: usize = 3;

/// The keys of the price table a model's row may stand under, the most exact first: the id as the engine gives it, then
/// without its suffixes (`base_id`); then the same two without what stands before the first `/` — the provider an engine
/// names its models by (pi: `agentverse-gate/gpt-6.2-sol`), a channel of the gate that relays another vendor's model
/// (`devin/claude-opus-5-5`) — for up to `PREFIXES` such parts. The caller looks the keys up in this order and takes the
/// first row it finds: a row of the channel's own comes before the row of the model the channel relays.
pub fn price_keys(model: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = model.trim();
    for _ in 0..=PREFIXES {
        for k in [rest.to_string(), base_id(rest)] { if !k.is_empty() && !out.contains(&k) { out.push(k); } }
        match rest.split_once('/') { Some((_, r)) => rest = r, None => break }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_by_the_price_of_their_kind() {
        let luna = Price { input: 0.10, output: 0.50, cache_read: 0.01, cache_write: 0.125 };
        // the numbers of the service's own test of a run's estimate (agents routines.rs): $0.20 + $0.50 + $0.10
        let t = Tokens { input: 2_000_000, output: 1_000_000, cache_read: 10_000_000, cache_write: 0 };
        assert!((estimate(&t, &luna) - 0.80).abs() < 1e-9);
        // each kind by its own price, the cache write too
        let one = |t: Tokens| estimate(&t, &Price { input: 1.0, output: 20.0, cache_read: 300.0, cache_write: 4000.0 });
        assert_eq!(one(Tokens { input: 1_000_000, ..Default::default() }), 1.0);
        assert_eq!(one(Tokens { output: 1_000_000, ..Default::default() }), 20.0);
        assert_eq!(one(Tokens { cache_read: 1_000_000, ..Default::default() }), 300.0);
        assert_eq!(one(Tokens { cache_write: 1_000_000, ..Default::default() }), 4000.0);
        assert_eq!(one(Tokens { input: 500_000, output: 500_000, cache_read: 500_000, cache_write: 500_000 }), 2160.5);
        // a turn of a small model costs a fraction of a cent and is not rounded away
        assert!((estimate(&Tokens { input: 1200, output: 80, ..Default::default() }, &luna) - 0.00016).abs() < 1e-12);
        // nothing to price; a model the owner marked as paid for otherwise
        assert_eq!(estimate(&Tokens::default(), &luna), 0.0);
        assert_eq!(estimate(&t, &Price::default()), 0.0);
        assert!(t.any() && !Tokens::default().any() && Tokens { cache_write: 1, ..Default::default() }.any());
        // counts no engine reports are still numbers, not a panic
        let huge = Tokens { input: u64::MAX, output: u64::MAX, cache_read: u64::MAX, cache_write: u64::MAX };
        assert!(estimate(&huge, &luna).is_finite());
        let mut sum = huge; sum.add(&t);
        assert_eq!(sum, huge, "a sum that does not fit stays at the top");
        let mut sum = t; sum.add(&Tokens { input: 1, output: 2, cache_read: 3, cache_write: 4 });
        assert_eq!(sum, Tokens { input: 2_000_001, output: 1_000_002, cache_read: 10_000_003, cache_write: 4 });
    }

    #[test]
    fn a_row_of_prices_is_finite_and_not_negative() {
        assert!(Price::default().valid() && Price { input: 8.0, output: 40.0, cache_read: 0.2, cache_write: 10.0 }.valid());
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01] {
            for p in [Price { input: bad, ..Default::default() }, Price { output: bad, ..Default::default() }, Price { cache_read: bad, ..Default::default() }, Price { cache_write: bad, ..Default::default() }] { assert!(!p.valid(), "{p:?}"); }
        }
    }

    #[test]
    fn the_keys_a_models_price_is_looked_up_by() {
        let keys = |m: &str| price_keys(m);
        // as the engine names it — Codex, Antigravity, Claude Code's last answer
        assert_eq!(keys("gpt-6.2-sol"), ["gpt-6.2-sol"]);
        assert_eq!(keys("gemini-4-hydrogen-high"), ["gemini-4-hydrogen-high"], "an effort at the end is the model's own name in the table");
        // without the suffixes: the key of Claude Code's `model_usage` carries `[1m]`
        assert_eq!(keys("claude-fable-5-2[1m]"), ["claude-fable-5-2[1m]", "claude-fable-5-2"]);
        assert_eq!(keys("gpt-6.2-sol:batch"), ["gpt-6.2-sol:batch", "gpt-6.2-sol"]);
        assert_eq!((base_id(" claude-opus-5-5[1m] "), base_id("x:batch[1m]"), base_id("x[1m]:batch"), base_id("x")), ("claude-opus-5-5".to_string(), "x".to_string(), "x[1m]".to_string(), "x".to_string()));
        // without the provider pi names its models by
        assert_eq!(keys("agentverse-gate/gpt-6.2-astra"), ["agentverse-gate/gpt-6.2-astra", "gpt-6.2-astra"]);
        // a channel of the gate: its own row first, then the model it relays
        assert_eq!(keys("devin/claude-opus-5-5"), ["devin/claude-opus-5-5", "claude-opus-5-5"]);
        assert_eq!(keys(" agentverse-gate/devin/claude-fable-5-1[1m] "), ["agentverse-gate/devin/claude-fable-5-1[1m]", "agentverse-gate/devin/claude-fable-5-1", "devin/claude-fable-5-1[1m]", "devin/claude-fable-5-1", "claude-fable-5-1[1m]", "claude-fable-5-1"]);
        // no key of nothing, none twice, a bounded number whatever the name
        assert!(keys("").is_empty() && keys("   ").is_empty());
        assert_eq!(keys("x/"), ["x/"]);
        assert_eq!(keys("a/b/c/d/e/f"), ["a/b/c/d/e/f", "b/c/d/e/f", "c/d/e/f", "d/e/f"]);
        assert!(keys(&"é/".repeat(100_000)).len() <= 2 * (PREFIXES + 1));
    }
}
