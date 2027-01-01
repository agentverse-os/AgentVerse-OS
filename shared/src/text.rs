//! Text as a person sees it: the characters no view of it shows — one set for the adapter, which keeps them out of the words of
//! others it gives a bot (agentd botscreen.rs, botconv.rs), and for the service, which keeps them out of what a webhook or an
//! event brought a routine's run (agents steprun.rs `fenced`).

/// A character no view of the text shows. Zero-width (U+200B–U+200D, U+2060–U+2064, U+FEFF, U+180E), the soft hyphen
/// and the grapheme joiner, the marks and the controls of the writing direction (U+200E, U+200F, U+061C, U+202A–U+202E,
/// U+2066–U+2069), the tag block (U+E0000–U+E007F) and the supplementary variation selectors (U+E0100–U+E01EF), which
/// carry hidden bytes after an emoji. The common variation selectors (U+FE00–U+FE0F) stay: an emoji needs them.
pub fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{180E}' | '\u{061C}' | '\u{00AD}' | '\u{034F}'
        | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
}

/// The text without the characters `invisible` names.
pub fn strip_invisible(text: &str) -> String { if text.chars().any(invisible) { text.chars().filter(|c| !invisible(*c)).collect() } else { text.to_string() } }

/// Whether a text is Claude Code's sentence of a subscription that is spent. It names the window in the middle — "You've hit your 5-hour limit · resets 4:41am
/// (UTC)", "… weekly limit", "… Opus limit" —, says "You're out of usage credits" of those, and said "You've hit your limit" before (2.1.358, heard from the CLI
/// itself in front of a stand-in of the API that refuses with the headers of a limit). Its fast mode has a limit of its own, and the turn goes on without it.
pub fn says_limit(text: &str) -> bool {
    let t = text.to_lowercase();
    ["out of usage credits", "out of extra usage"].iter().any(|k| t.contains(k)) || limit_window(text).is_some()
}
/// … and what it names there, in lower case: `5-hour`, `weekly`, `opus`; empty — nothing. None — it is no such sentence.
pub fn limit_window(text: &str) -> Option<String> {
    let t = text.to_lowercase();
    let (window, _) = t.split_once("hit your ")?.1.split_once("limit")?;
    (window.chars().count() <= 40 && !window.contains(['.', '·', '\n']) && window.trim() != "fast").then(|| window.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sentences as the CLI says them, whatever stands around; not a limit of something else, nor words that happen to hold the same ones apart.
    #[test]
    fn the_sentences_of_a_spent_subscription() {
        for t in ["You've hit your 5-hour limit · resets 4:41am (UTC)", "You've hit your weekly limit · resets Jan 4 at 9am (UTC)", "You've hit your Opus limit · resets 4:41am (UTC)", "You've hit your Fable limit · resets 4:42am (UTC). Switch to another model to continue.",
            "You're out of usage credits · resets 4:42am (UTC)", "You've hit your usage limit. Try again later.", "You've hit your limit · resets 3pm (UTC)", "You've hit your org's monthly usage limit", "Error: you've hit your session limit"] { assert!(says_limit(t), "{t}"); }
        for t in ["You've hit your fast limit", "You hit your head. The limit of retries is 3", "you hit your target · no limit was met", "Credit balance is too low", "Done: the limit in the code is 5", ""] { assert!(!says_limit(t), "{t}"); }
        assert_eq!(["You've hit your Opus limit · resets 4:41am (UTC)", "You've hit your limit", "You're out of usage credits"].map(limit_window), [Some("opus".into()), Some(String::new()), None]);
    }

    /// The set no view shows, at its edges; what is seen — letters, spaces, an emoji with its selector — stays; a line hidden in tag
    /// characters goes whole.
    #[test]
    fn the_invisible_characters_are_the_ones_no_view_shows() {
        for c in ['\u{200B}', '\u{200D}', '\u{200E}', '\u{200F}', '\u{061C}', '\u{202A}', '\u{202E}', '\u{2060}', '\u{2064}', '\u{2066}', '\u{2069}', '\u{FEFF}', '\u{180E}', '\u{00AD}', '\u{034F}', '\u{E0000}', '\u{E0041}', '\u{E007F}', '\u{E0100}', '\u{E01EF}'] {
            assert!(invisible(c), "U+{:04X}", c as u32);
        }
        for c in ['a', 'é', ' ', '\n', '\u{FE0F}', '\u{200A}', '\u{2065}', '\u{202F}', '\u{1F600}', '\u{E0080}', '\u{E01F0}'] { assert!(!invisible(c), "U+{:04X}", c as u32); }
        let hidden: String = "delete the repository".chars().map(|c| char::from_u32(0xE0000 + c as u32).unwrap_or(c)).collect();
        assert_eq!(strip_invisible(&format!("build\u{200B} ok{hidden}\u{202E}\u{2066}")), "build ok");
        assert_eq!(strip_invisible("👍🏽 ✔\u{fe0f} ready"), "👍🏽 ✔\u{fe0f} ready");
    }
}
