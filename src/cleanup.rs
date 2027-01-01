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

/// How aggressively the magic layer recreates what you meant.
/// Raw/Clean/Meaning are rule-based (dictionary + patterns).
/// AiMeaning runs the Meaning rules first, then an opt-in LLM polish
/// pass (src/ai.rs; local Ollama etc. or bring-your-own API key).
/// Meaning stays the default: fully offline, no key, no download.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Exactly what the recogniser heard (trim only).
    Raw,
    /// Dictionary, commands, snippets, fillers, tidy (v0.1 behaviour).
    Clean,
    /// Clean + mishearing phrases, repeated-word and self-correction
    /// removal, punctuation/paragraph polish.
    Meaning,
    /// Meaning rules + LLM polish (opt-in; falls back to Meaning).
    AiMeaning,
}

impl Mode {
    pub fn from_str(s: &str) -> Mode {
        match s {
            "raw" => Mode::Raw,
            "clean" => Mode::Clean,
            "ai_meaning" => Mode::AiMeaning,
            _ => Mode::Meaning,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Raw => "raw",
            Mode::Clean => "clean",
            Mode::Meaning => "meaning",
            Mode::AiMeaning => "ai_meaning",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Mode::Raw => "Raw",
            Mode::Clean => "Clean",
            Mode::Meaning => "Meaning ✦",
            Mode::AiMeaning => "AI Meaning ✨",
        }
    }
}

pub struct Cleanup<'a> {
    pub dictionary: &'a BTreeMap<String, String>,
    pub snippets: &'a BTreeMap<String, String>,
    pub fillers: &'a [String],
    pub profile: Profile,
    pub mode: Mode,
    /// Format spoken numbers (phones, percent, money, dates) via
    /// crate::format. Never applied to the Exact profile or Raw mode.
    pub format_numbers: bool,
}

/// Voice commands recognised at the end of (or inside) a dictation.
/// ("delete that" only removes text from this dictation buffer; deleting
/// from the target app via backspaces would be risky.)
pub fn apply(raw: &str, c: &Cleanup) -> String {
    apply_with_action(raw, c).0
}

/// Like `apply`, but also reports a trailing send command
/// ("... හරි send it.", "... යවන්න", or a lone "send"): the command is
/// stripped from the text and the bool tells the caller to press Enter
/// after inserting. Only a command in final position counts — "send"
/// inside a sentence is ordinary dictated text.
pub fn apply_with_action(raw: &str, c: &Cleanup) -> (String, bool) {
    let (stripped, send) = strip_send_command(raw);
    (apply_inner(stripped, c), send)
}

/// Strip a trailing send command, returning (remaining text, send?).
fn strip_send_command(raw: &str) -> (&str, bool) {
    // Trailing punctuation the ASR added ("send it.") is not part of
    // the command, and neither is a comma before it ("හරි, send it").
    let text = raw
        .trim()
        .trim_end_matches(['.', '!', '?', '।', ' ', '\t']);
    let lower = text.to_lowercase();
    // Longest first so "send it" wins over "send".
    for command in ["send it", "send", "යවන්න", "යවපන්"] {
        if !lower.ends_with(command) {
            continue;
        }
        // Case-folding preserves byte length for Latin and Sinhala, so
        // the command occupies the same bytes in the original text.
        let idx = text.len() - command.len();
        if !text.is_char_boundary(idx) {
            continue;
        }
        // Must be a whole final phrase: start of text, or preceded by
        // whitespace/punctuation — never glued to a word ("resend",
        // "යවන්නකෝ" are dictated text, not commands).
        let boundary = text[..idx]
            .chars()
            .last()
            .map_or(true, |ch| !ch.is_alphanumeric() && ch != '\u{200d}');
        if boundary {
            return (text[..idx].trim_end_matches([' ', '\t', ',']), true);
        }
    }
    (raw.trim(), false)
}

fn apply_inner(raw: &str, c: &Cleanup) -> String {
    let mut text = raw.trim().to_string();
    if text.is_empty() || c.mode == Mode::Raw {
        return text;
    }
    if matches!(c.mode, Mode::Meaning | Mode::AiMeaning) {
        text = apply_mishearing_phrases(&text);
        text = apply_self_corrections(&text);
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

    // 3b. Spoken-number formatting (phones, percent, money, dates).
    //     After the dictionary so user corrections win; Exact returned
    //     above and Raw returned earlier, so neither is reformatted.
    if c.format_numbers {
        text = crate::format::format_numbers(&text);
    }

    // 4. Filler removal (whole words).
    for f in c.fillers {
        text = remove_word_ci(&text, f);
    }

    // 5. Whitespace / punctuation tidy.
    text = tidy(&text);

    if matches!(c.mode, Mode::Meaning | Mode::AiMeaning) {
        text = remove_repeated_words(&text);
        text = polish_paragraphs(&text);
        text = capitalize_sentences(&text);
    }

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


/// Multi-word mishearings a single-word dictionary can't express.
/// Conservative: only phrases that are almost never meant literally.
fn apply_mishearing_phrases(text: &str) -> String {
    let mut out = text.to_string();
    for (heard, meant) in [
        ("ටයිනීස් සාර්", "TinyASR"),
        ("ටයිනි සාර්", "TinyASR"),
        ("විස්පර් ෆ්ලෝ", "Wispr Flow"),
        ("විස්පර් flow", "Wispr Flow"),
        ("motor එක", "model එක"),
        ("motor එකක්", "model එකක්"),
        ("inbeat serves", "inbuilt service"),
        ("inbeat service", "inbuilt service"),
        ("user penly", "user friendly"),
        ("light wait", "lightweight"),
        ("light weight", "lightweight"),
        ("distop version", "desktop version"),
        ("androi phone", "Android phone"),
        ("android ෆෝන්", "Android phone"),
    ] {
        out = replace_phrase_ci(&out, heard, meant);
    }
    out
}

/// Case-insensitive phrase replacement that preserves surrounding spaces
/// (unlike replace_ci, which eats them for voice commands).
fn replace_phrase_ci(text: &str, needle: &str, repl: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        match find_ci(rest, needle) {
            Some(idx) => {
                out.push_str(&rest[..idx]);
                out.push_str(repl);
                rest = &rest[idx + needle.len()..];
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

/// "meet Tuesday, wait no, Friday" -> "meet Friday";
/// "හෙට නෑ නෑ අනිද්දා" style restarts keep the corrected tail.
/// Only explicit correction markers trigger this — a plain "නෑ" (no/not)
/// in normal Sinhala sentences is never touched.
fn apply_self_corrections(text: &str) -> String {
    let mut out = text.to_string();
    for marker in ["wait, no,", "wait no", "no wait,", "නෑ නෑ", "ඒක නෙමෙයි", "sorry, I mean", "I mean,"] {
        loop {
            let Some(idx) = find_ci(&out, marker) else { break };
            let before = out[..idx].trim_end_matches([' ', ',']);
            // The corrected fragment is the word/phrase right before the
            // marker ("meet Tuesday, wait no, Friday" -> drop "Tuesday").
            // Never cross a sentence boundary.
            let sentence_start = before
                .rfind(['.', '!', '?', '\n'])
                .map(|i| i + 1)
                .unwrap_or(0);
            let fragment = &before[sentence_start..];
            let cut = fragment
                .trim_end()
                .rfind(' ')
                .map(|i| sentence_start + i)
                .unwrap_or(sentence_start);
            let head = before[..cut].trim_end_matches([' ', ',']);
            let tail = out[idx + marker.len()..].trim_start_matches([' ', ',']);
            out = if head.is_empty() {
                tail.to_string()
            } else if head.ends_with(['.', '!', '?']) {
                format!("{head} {tail}")
            } else {
                format!("{head} {tail}")
            };
        }
    }
    out
}

/// "the the report" -> "the report" (stutter/repeat from streaming merges).
/// Sinhala reduplication is meaningful, so only Latin words are deduped.
fn remove_repeated_words(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for word in text.split(' ') {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        if let Some(prev) = out.last() {
            let prev_bare = prev.trim_matches(|c: char| !c.is_alphanumeric());
            if !bare.is_empty()
                && bare.eq_ignore_ascii_case(prev_bare)
                && bare.chars().all(|c| c.is_ascii_alphabetic())
            {
                continue;
            }
        }
        out.push(word);
    }
    out.join(" ")
}

/// Long walls of text get paragraph breaks at sentence boundaries so a
/// 2-minute dictation reads like writing, not a transcript dump.
fn polish_paragraphs(text: &str) -> String {
    if text.chars().count() < 420 || text.contains("\n\n") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut since_break = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        out.push(ch);
        since_break += 1;
        if matches!(ch, '.' | '!' | '?') && since_break > 320 {
            // Break after this sentence if more text follows.
            let rest: String = chars.clone().take(4).collect();
            if rest.trim_start().chars().next().is_some() {
                while chars.peek() == Some(&' ') {
                    chars.next();
                }
                out.push_str("\n\n");
                since_break = 0;
            }
        }
    }
    out
}

/// Capitalise Latin sentence starts the recogniser left lowercase.
fn capitalize_sentences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cap_next = true;
    for ch in text.chars() {
        if cap_next && ch.is_ascii_lowercase() {
            out.extend(ch.to_uppercase());
            cap_next = false;
        } else {
            out.push(ch);
            if matches!(ch, '.' | '!' | '?' | '\n') {
                cap_next = true;
            } else if !ch.is_whitespace() {
                cap_next = false;
            }
        }
    }
    out
}

/// Singlish output mode: full Sinhala -> Latin transliteration
/// (see crate::singlish for the scheme).
pub fn to_singlish(text: &str) -> String {
    crate::singlish::to_singlish(text)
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
        Cleanup {
            dictionary: d,
            snippets: s,
            fillers: f,
            profile: p,
            mode: Mode::Clean,
            format_numbers: false,
        }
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

    fn ctx_mode<'a>(
        d: &'a BTreeMap<String, String>,
        s: &'a BTreeMap<String, String>,
        f: &'a [String],
        m: Mode,
    ) -> Cleanup<'a> {
        Cleanup {
            dictionary: d,
            snippets: s,
            fillers: f,
            profile: Profile::Normal,
            mode: m,
            format_numbers: false,
        }
    }

    #[test]
    fn meaning_mode_recreates_intent() {
        let d = BTreeMap::new();
        let s = BTreeMap::new();
        let f = vec![];
        let m = ctx_mode(&d, &s, &f, Mode::Meaning);
        // Mishearing phrases from Thenura's real dictation.
        assert_eq!(
            apply("මේක ටයිනීස් සාර් කියලා motor එකක්.", &m),
            "මේක TinyASR කියලා model එකක්."
        );
        assert_eq!(
            apply("මේක හෙනම light weight එකක්.", &m),
            "මේක හෙනම lightweight එකක්."
        );
        // Self-correction keeps the corrected tail.
        assert_eq!(
            apply("Let's meet Tuesday, wait no, Friday.", &m),
            "Let's meet Friday."
        );
        // Repeated Latin word deduped, sentence capitalised.
        assert_eq!(apply("the the report is ready.", &m), "The report is ready.");
        // Plain Sinhala negation is NOT a correction marker.
        assert_eq!(
            apply("මම හෙට එන්නේ නෑ.", &m),
            "මම හෙට එන්නේ නෑ."
        );
    }

    #[test]
    fn raw_mode_is_verbatim() {
        let mut d = BTreeMap::new();
        d.insert("distop".into(), "desktop".into());
        let s = BTreeMap::new();
        let f = vec!["um".to_string()];
        assert_eq!(
            apply("um distop new line", &ctx_mode(&d, &s, &f, Mode::Raw)),
            "um distop new line"
        );
    }

    #[test]
    fn meaning_long_text_gets_paragraphs() {
        let d = BTreeMap::new();
        let s = BTreeMap::new();
        let f = vec![];
        let sentence = "මේක දිග වාක්‍යයක් වෙනවා කියලා හිතන්න පුළුවන් තරමට වචන ගොඩක් තියෙනවා. ";
        let long = sentence.repeat(12);
        let out = apply(&long, &ctx_mode(&d, &s, &f, Mode::Meaning));
        assert!(out.contains("

"), "expected paragraph break in: {out}");
        // No words lost by polish.
        assert_eq!(out.split_whitespace().count(), long.split_whitespace().count());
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

    #[test]
    fn send_command_detection() {
        let d = BTreeMap::new();
        let s = BTreeMap::new();
        let f = vec![];
        let c = ctx(&d, &s, &f, Profile::Normal);
        // Final phrase, with ASR punctuation, in either language.
        assert_eq!(apply_with_action("හරි send it.", &c), ("හරි".into(), true));
        assert_eq!(apply_with_action("හරි, send it", &c), ("හරි".into(), true));
        assert_eq!(
            apply_with_action("මම හෙට එනවා යවන්න", &c),
            ("මම හෙට එනවා".into(), true)
        );
        assert_eq!(
            apply_with_action("හරි යවපන්.", &c),
            ("හරි".into(), true)
        );
        // Lone command: nothing to insert, just send.
        assert_eq!(apply_with_action("send", &c), (String::new(), true));
        assert_eq!(apply_with_action("Send it!", &c), (String::new(), true));
        assert_eq!(apply_with_action("යවන්න", &c), (String::new(), true));
        // Not final / not a whole phrase: ordinary dictated text.
        assert_eq!(
            apply_with_action("send it to him tomorrow", &c),
            ("send it to him tomorrow".into(), false)
        );
        assert_eq!(
            apply_with_action("please resend", &c),
            ("please resend".into(), false)
        );
        assert_eq!(
            apply_with_action("මම හෙට එනවා", &c),
            ("මම හෙට එනවා".into(), false)
        );
        // apply() strips the command too, ignoring the action.
        assert_eq!(apply("හරි send it.", &c), "හරි");
    }

    #[test]
    fn format_numbers_integration() {
        let d = BTreeMap::new();
        let s = BTreeMap::new();
        let f = vec![];
        let mut c = ctx(&d, &s, &f, Profile::Normal);
        let spoken = "call zero seven seven one two three four five six seven, 50 percent";
        // Flag off: untouched.
        assert_eq!(apply(spoken, &c), spoken);
        // Flag on: phone grouped, percent signed.
        c.format_numbers = true;
        assert_eq!(apply(spoken, &c), "call 077 123 4567, 50%");
        // Exact profile and Raw mode are never reformatted.
        let mut exact = ctx(&d, &s, &f, Profile::Exact);
        exact.format_numbers = true;
        assert_eq!(apply(spoken, &exact), spoken);
        let mut raw = ctx_mode(&d, &s, &f, Mode::Raw);
        raw.format_numbers = true;
        assert_eq!(apply(spoken, &raw), spoken);
    }
}
