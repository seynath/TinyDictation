//! The "magic" layer: turns raw ASR output into text you actually want to send.
//! Everything here is local, deterministic and user-editable via JSON config.

use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    /// Normal apps: full cleanup.
    Normal,
    /// Chat apps: casual, no trailing period.
    Casual,
    /// Terminals / code editors: exact words, no cleanup beyond dictionary.
    Exact,
}

pub struct Cleanup<'a> {
    pub dictionary: &'a BTreeMap<String, String>,
    pub snippets: &'a BTreeMap<String, String>,
    pub fillers: &'a [String],
    pub profile: Profile,
}

/// Voice commands recognised at the end of (or inside) a dictation.
/// Returns (text, action) where action may request deleting the previous
/// sentence from the target app (handled by the caller via backspaces is
/// risky, so "delete that" only removes it from this dictation buffer).
pub fn apply(raw: &str, c: &Cleanup) -> String {
    let mut text = raw.trim().to_string();
    if text.is_empty() {
        return text;
    }

    // 1. Snippets: whole-dictation trigger phrase -> expansion.
    let key = text
        .trim_end_matches(['.', '!', '?', '।'])
        .trim()
        .to_lowercase();
    for (trigger, expansion) in c.snippets {
        if key == trigger.to_lowercase() {
            return expansion.clone();
        }
    }

    // 2. Voice commands (English + Sinhala).
    text = replace_ci(&text, "new paragraph", "\n\n");
    text = replace_ci(&text, "අලුත් ඡේදය", "\n\n");
    text = replace_ci(&text, "new line", "\n");
    text = replace_ci(&text, "අලුත් පේළිය", "\n");
    if let Some(idx) = find_ci(&text, "delete that").or_else(|| find_ci(&text, "ඒක මකන්න")) {
        text.truncate(idx);
        text = drop_last_sentence(&text);
    }

    // 3. Correction dictionary: exact whole-word replacement (case-insensitive
    //    match, replacement used as written). This is where "distop" -> "desktop"
    //    style fixes for English loanwords in Sinhala dictation live.
    text = apply_dictionary(&text, c.dictionary);

    if c.profile == Profile::Exact {
        return text.trim().to_string();
    }

    // 4. Filler removal (whole words).
    for f in c.fillers {
        text = remove_word_ci(&text, f);
    }

    // 5. Whitespace / punctuation tidy.
    text = tidy(&text);

    // 6. Casual profile: drop a single trailing period (chat style).
    if c.profile == Profile::Casual {
        if text.ends_with('.') && !text.ends_with("..") {
            text.pop();
        }
    }
    text.trim().to_string()
}

fn drop_last_sentence(text: &str) -> String {
    let t = text.trim_end();
    // Keep everything up to the last sentence-ending punctuation that is
    // followed by more text (the sentence being deleted).
    let mut boundary = None;
    for (i, ch) in t.char_indices() {
        if matches!(ch, '.' | '!' | '?' | '\n') && i + ch.len_utf8() < t.len() {
            boundary = Some(i + ch.len_utf8());
        }
    }
    match boundary {
        Some(end) => t[..end].trim_end().to_string(),
        None => String::new(),
    }
}

fn apply_dictionary(text: &str, dict: &BTreeMap<String, String>) -> String {
    if dict.is_empty() {
        return text.to_string();
    }
    let lower: BTreeMap<String, &String> =
        dict.iter().map(|(k, v)| (k.to_lowercase(), v)).collect();
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        match lower.get(&word.to_lowercase()) {
            Some(repl) => out.push_str(repl),
            None => out.push_str(word),
        }
        word.clear();
    };
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '\'' {
            word.push(ch);
        } else {
            flush(&mut word, &mut out);
            out.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn remove_word_ci(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split(' ') {
        let bare = part.trim_matches(|c: char| !c.is_alphanumeric());
        if bare.eq_ignore_ascii_case(word) {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    hay.to_lowercase().find(&needle.to_lowercase())
}

fn replace_ci(text: &str, needle: &str, repl: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        match find_ci(rest, needle) {
            Some(idx) => {
                // Eat surrounding spaces/punctuation the ASR added around the command.
                let before = rest[..idx].trim_end_matches([' ', ',', '.']);
                out.push_str(before);
                out.push_str(repl);
                rest = rest[idx + needle.len()..].trim_start_matches([' ', ',', '.']);
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut last_space = true; // trims leading space
    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' => {
                if !last_space {
                    // No space before punctuation.
                    match chars.peek() {
                        Some('.' | ',' | '!' | '?' | ':' | ';') => {}
                        _ => out.push(' '),
                    }
                    last_space = true;
                }
            }
            '\n' => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push('\n');
                last_space = true;
            }
            _ => {
                out.push(ch);
                last_space = false;
            }
        }
    }
    out.trim().to_string()
}

/// Singlish output mode (backlog, partial): transliterate Sinhala script to
/// Latin. A small built-in table covers common letters; full accuracy needs a
/// proper scheme, so this is behind a config flag and marked partial.
pub fn to_singlish(text: &str) -> String {
    // Intentionally conservative: only map standalone common words for now.
    let map: &[(&str, &str)] = &[
        ("මම", "mama"),
        ("ඔයා", "oya"),
        ("එක", "eka"),
        ("නෑ", "naa"),
        ("ඔව්", "ow"),
        ("හරි", "hari"),
        ("කියලා", "kiyala"),
        ("වගේ", "wage"),
        ("මේක", "meka"),
        ("ඒක", "eka"),
    ];
    let mut out = text.to_string();
    for (si, la) in map {
        out = out.replace(si, la);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(
        d: &'a BTreeMap<String, String>,
        s: &'a BTreeMap<String, String>,
        f: &'a [String],
        p: Profile,
    ) -> Cleanup<'a> {
        Cleanup { dictionary: d, snippets: s, fillers: f, profile: p }
    }

    #[test]
    fn dictionary_fixes_loanwords() {
        let mut d = BTreeMap::new();
        d.insert("distop".into(), "desktop".into());
        d.insert("brows".into(), "browser".into());
        let s = BTreeMap::new();
        let f = vec![];
        assert_eq!(
            apply("distop එකේ brows එක", &ctx(&d, &s, &f, Profile::Normal)),
            "desktop එකේ browser එක"
        );
    }

    #[test]
    fn commands_and_fillers() {
        let d = BTreeMap::new();
        let s = BTreeMap::new();
        let f = vec!["um".to_string(), "uh".to_string()];
        assert_eq!(
            apply("Um hello new line world.", &ctx(&d, &s, &f, Profile::Normal)),
            "hello\nworld."
        );
        assert_eq!(
            apply("hello.", &ctx(&d, &s, &f, Profile::Casual)),
            "hello"
        );
        assert_eq!(
            apply("um git status", &ctx(&d, &s, &f, Profile::Exact)),
            "um git status"
        );
    }

    #[test]
    fn snippet_expansion() {
        let d = BTreeMap::new();
        let mut s = BTreeMap::new();
        s.insert("my email".into(), "hello@example.com".into());
        let f = vec![];
        assert_eq!(
            apply("My email.", &ctx(&d, &s, &f, Profile::Normal)),
            "hello@example.com"
        );
    }

    #[test]
    fn delete_that_drops_sentence() {
        let d = BTreeMap::new();
        let s = BTreeMap::new();
        let f = vec![];
        assert_eq!(
            apply("First one. Wrong thing delete that", &ctx(&d, &s, &f, Profile::Normal)),
            "First one."
        );
    }
}
