//! Spoken-number formatting: turns dictated numbers into written ones.
//!
//! Conservative by design — normal sentences must survive untouched
//! ("one of the" stays words). Only unambiguous shapes convert:
//! - runs of >= 5 spoken digit-words (English or Sinhala) -> digits,
//!   with Sri Lankan phone grouping for 10 digits starting with 0:
//!   "zero seven seven one two three four five six seven" -> "077 123 4567"
//!   ("double seven" / "triple seven" count inside a run)
//! - "50 percent" / "50 ප්‍රතිශතය" -> "50%"
//! - "රුපියල් 5000" / "5000 rupees" / "rs 5000" -> "Rs. 5,000"
//! - dates with a year -> ISO: "1 January 2027", "January 1, 2027",
//!   "January first twenty twenty seven", "first of January 2027"
//!   all -> "2027-01-01". No year, no conversion.

struct Token<'a> {
    text: &'a str,
    lower: String,
    start: usize,
    end: usize,
}

pub fn format_numbers(text: &str) -> String {
    let tokens = tokenize(text);
    if tokens.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize; // byte offset already copied to `out`
    let mut i = 0usize;
    while i < tokens.len() {
        let matched = try_date(text, &tokens, i)
            .or_else(|| try_money(text, &tokens, i))
            .or_else(|| try_percent(text, &tokens, i))
            .or_else(|| try_digit_run(text, &tokens, i));
        out.push_str(&text[last..tokens[i].start]);
        match matched {
            Some((consumed, replacement)) => {
                out.push_str(&replacement);
                last = tokens[i + consumed - 1].end;
                i += consumed;
            }
            None => {
                out.push_str(tokens[i].text);
                last = tokens[i].end;
                i += 1;
            }
        }
    }
    out.push_str(&text[last..]);
    out
}

/// Word tokens: letters/digits (incl. the Sinhala block and joiners, so
/// ශුන්‍ය stays one token), with "," / "." kept inside numbers
/// ("5,000", "50.5"). Everything else is separator, preserved verbatim.
fn tokenize(text: &str) -> Vec<Token<'_>> {
    fn is_word_char(ch: char) -> bool {
        ch.is_alphanumeric()
            || ('\u{0d80}'..='\u{0dff}').contains(&ch)
            || ch == '\u{200d}'
            || ch == '\u{200c}'
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !is_word_char(chars[i].1) {
            i += 1;
            continue;
        }
        let start = chars[i].0;
        let mut end = start + chars[i].1.len_utf8();
        i += 1;
        while i < chars.len() {
            let (byte, ch) = chars[i];
            if is_word_char(ch) {
                end = byte + ch.len_utf8();
                i += 1;
            } else if (ch == ',' || ch == '.')
                && text[..byte].chars().last().is_some_and(|c| c.is_ascii_digit())
                && chars.get(i + 1).is_some_and(|&(_, c)| c.is_ascii_digit())
            {
                // Thousands separator / decimal point inside a number.
                end = byte + 1;
                i += 1;
            } else {
                break;
            }
        }
        let slice = &text[start..end];
        tokens.push(Token {
            text: slice,
            lower: slice.to_lowercase(),
            start,
            end,
        });
    }
    tokens
}

/// Separator between two adjacent tokens is "soft" (spaces, a comma or
/// a hyphen) — patterns never reach across sentence punctuation.
fn soft_sep(text: &str, tokens: &[Token], a: usize, b: usize) -> bool {
    text[tokens[a].end..tokens[b].start]
        .chars()
        .all(|c| c.is_whitespace() || c == ',' || c == '-')
}

fn soft_span(text: &str, tokens: &[Token], start: usize, consumed: usize) -> bool {
    (start..start + consumed.saturating_sub(1)).all(|k| soft_sep(text, tokens, k, k + 1))
}

fn word<'a>(tokens: &'a [Token], i: usize) -> Option<&'a str> {
    tokens.get(i).map(|t| t.lower.as_str())
}

// ---------------------------------------------------------------- digits

fn digit_word(w: &str) -> Option<u8> {
    Some(match w {
        "zero" | "oh" | "බිංදුව" | "ශුන්‍ය" | "ශුන්ය" => 0,
        "one" | "එක" => 1,
        "two" | "දෙක" => 2,
        "three" | "තුන" => 3,
        "four" | "හතර" => 4,
        "five" | "පහ" => 5,
        "six" | "හය" => 6,
        "seven" | "හත" => 7,
        "eight" | "අට" => 8,
        "nine" | "නවය" => 9,
        _ => return None,
    })
}

fn try_digit_run(text: &str, tokens: &[Token], start: usize) -> Option<(usize, String)> {
    let mut digits: Vec<u8> = Vec::new();
    let mut j = start;
    while j < tokens.len() {
        if j > start && !soft_sep(text, tokens, j - 1, j) {
            break;
        }
        let w = tokens[j].lower.as_str();
        if let Some(d) = digit_word(w) {
            digits.push(d);
            j += 1;
        } else if (w == "double" || w == "triple")
            && tokens.get(j + 1).is_some_and(|t| digit_word(&t.lower).is_some())
            && soft_sep(text, tokens, j, j + 1)
        {
            let d = digit_word(&tokens[j + 1].lower).unwrap();
            let n = if w == "double" { 2 } else { 3 };
            digits.extend(std::iter::repeat(d).take(n));
            j += 2;
        } else {
            break;
        }
    }
    // Short runs are ordinary speech ("one of the", "double seven").
    if digits.len() < 5 {
        return None;
    }
    let plain: String = digits.iter().map(|d| char::from(b'0' + d)).collect();
    let formatted = if digits.len() == 10 && digits[0] == 0 {
        // Sri Lankan phone: 077 123 4567. Other lengths stay plain.
        format!("{} {} {}", &plain[0..3], &plain[3..6], &plain[6..10])
    } else {
        plain
    };
    Some((j - start, formatted))
}

// ---------------------------------------------------------------- percent

fn is_number_token(t: &Token) -> bool {
    // Digits with optional thousands commas and one decimal part.
    let s = t.text;
    !s.is_empty()
        && s.chars().next().is_some_and(|c| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.')
        && s.matches('.').count() <= 1
}

fn try_percent(text: &str, tokens: &[Token], i: usize) -> Option<(usize, String)> {
    // "50 percent" / "50 ප්‍රතිශතය"
    if is_number_token(&tokens[i])
        && matches!(word(tokens, i + 1), Some("percent" | "ප්‍රතිශතය" | "ප්‍රතිශතයක්"))
        && soft_sep(text, tokens, i, i + 1)
    {
        return Some((2, format!("{}%", tokens[i].text)));
    }
    // "සියයට 50" (per-hundred 50)
    if tokens[i].lower == "සියයට"
        && tokens.get(i + 1).is_some_and(is_number_token)
        && soft_sep(text, tokens, i, i + 1)
    {
        return Some((2, format!("{}%", tokens[i + 1].text)));
    }
    None
}

// ---------------------------------------------------------------- money

fn thousands(int_digits: &str) -> String {
    let digits = int_digits.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let mut out = String::new();
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn format_amount(t: &Token) -> Option<String> {
    if !is_number_token(t) {
        return None;
    }
    let cleaned: String = t.text.chars().filter(|&c| c != ',').collect();
    let (int, frac) = match cleaned.split_once('.') {
        Some((int, frac)) => (int, Some(frac)),
        None => (cleaned.as_str(), None),
    };
    let mut out = format!("Rs. {}", thousands(int));
    if let Some(frac) = frac {
        out.push('.');
        out.push_str(frac);
    }
    Some(out)
}

fn try_money(text: &str, tokens: &[Token], i: usize) -> Option<(usize, String)> {
    let w = tokens[i].lower.as_str();
    // Prefix: "රුපියල් 5000", "rs 5000", "Rs. 5000", "රු. 5000"
    if matches!(w, "රුපියල්" | "රු" | "rs" | "rupees" | "lkr") {
        if let Some(amount) = tokens.get(i + 1) {
            let sep = &text[tokens[i].end..amount.start];
            let sep_ok = soft_sep(text, tokens, i, i + 1)
                || sep.trim() == "."
                || sep.trim().is_empty();
            if sep_ok {
                if let Some(formatted) = format_amount(amount) {
                    return Some((2, formatted));
                }
            }
        }
        return None;
    }
    // Suffix: "5000 rupees", "5000 රුපියල්"
    if is_number_token(&tokens[i])
        && matches!(word(tokens, i + 1), Some("rupees" | "රුපියල්" | "lkr"))
        && soft_sep(text, tokens, i, i + 1)
    {
        return format_amount(&tokens[i]).map(|f| (2, f));
    }
    None
}

// ---------------------------------------------------------------- dates

fn month(w: &str) -> Option<u32> {
    Some(match w {
        "january" | "jan" => 1,
        "february" | "feb" => 2,
        "march" | "mar" => 3,
        "april" | "apr" => 4,
        "may" => 5,
        "june" | "jun" => 6,
        "july" | "jul" => 7,
        "august" | "aug" => 8,
        "september" | "sep" | "sept" => 9,
        "october" | "oct" => 10,
        "november" | "nov" => 11,
        "december" | "dec" => 12,
        _ => return None,
    })
}

fn ordinal_word(w: &str) -> Option<u32> {
    Some(match w {
        "first" => 1,
        "second" => 2,
        "third" => 3,
        "fourth" => 4,
        "fifth" => 5,
        "sixth" => 6,
        "seventh" => 7,
        "eighth" => 8,
        "ninth" => 9,
        "tenth" => 10,
        "eleventh" => 11,
        "twelfth" => 12,
        "thirteenth" => 13,
        "fourteenth" => 14,
        "fifteenth" => 15,
        "sixteenth" => 16,
        "seventeenth" => 17,
        "eighteenth" => 18,
        "nineteenth" => 19,
        "twentieth" => 20,
        "thirtieth" => 30,
        _ => return None,
    })
}

/// Day of month at token `i`: "1", "1st", "first", "twenty first".
fn day_at(tokens: &[Token], i: usize) -> Option<(u32, usize)> {
    let w = word(tokens, i)?;
    // "twenty first" / "thirty first" (hyphen arrives as separator).
    if matches!(w, "twenty" | "thirty") {
        if let Some(unit) = word(tokens, i + 1).and_then(ordinal_word) {
            if unit < 10 {
                let base = if w == "twenty" { 20 } else { 30 };
                return Some((base + unit, 2));
            }
        }
    }
    if let Some(d) = ordinal_word(w) {
        return Some((d, 1));
    }
    // Plain or suffixed number: "1", "01", "1st", "23rd".
    let digits: String = w.chars().take_while(|c| c.is_ascii_digit()).collect();
    let suffix = &w[digits.len()..];
    if !digits.is_empty() && matches!(suffix, "" | "st" | "nd" | "rd" | "th") {
        if let Ok(d) = digits.parse::<u32>() {
            if (1..=31).contains(&d) {
                return Some((d, 1));
            }
        }
    }
    None
}

fn small_word(w: &str) -> Option<u32> {
    // 0..=19 as spoken in years.
    Some(match w {
        "zero" | "oh" => 0,
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        _ => return None,
    })
}

fn tens_word(w: &str) -> Option<u32> {
    Some(match w {
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "seventy" => 70,
        "eighty" => 80,
        "ninety" => 90,
        _ => return None,
    })
}

/// 0..=99 in words: "seven", "oh seven", "twenty seven", "twenty".
fn under_100_at(tokens: &[Token], i: usize) -> Option<(u32, usize)> {
    let w = word(tokens, i)?;
    if w == "oh" {
        let unit = word(tokens, i + 1).and_then(small_word)?;
        if unit < 10 {
            return Some((unit, 2));
        }
        return None;
    }
    if let Some(tens) = tens_word(w) {
        if let Some(unit) = word(tokens, i + 1).and_then(small_word) {
            if (1..10).contains(&unit) {
                return Some((tens + unit, 2));
            }
        }
        return Some((tens, 1));
    }
    small_word(w).map(|n| (n, 1))
}

/// Year at token `i`: "2027", "twenty twenty seven",
/// "two thousand twenty seven", "nineteen ninety nine", "twenty oh seven".
/// A bare "twenty seven" is NOT a year (too ambiguous in speech).
fn year_at(tokens: &[Token], i: usize) -> Option<(u32, usize)> {
    let w = word(tokens, i)?;
    // Four-digit year.
    if w.len() == 4 && w.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(y) = w.parse::<u32>() {
            if (1000..=2999).contains(&y) {
                return Some((y, 1));
            }
        }
        return None;
    }
    // "two thousand [and] [twenty seven]"
    if w == "two" && word(tokens, i + 1) == Some("thousand") {
        let mut j = i + 2;
        if word(tokens, j) == Some("and") {
            j += 1;
            return under_100_at(tokens, j).map(|(n, c)| (2000 + n, j - i + c));
        }
        return match under_100_at(tokens, j) {
            Some((n, c)) => Some((2000 + n, 2 + c)),
            None => Some((2000, 2)),
        };
    }
    // "twenty twenty seven" / "nineteen ninety nine" / "twenty oh seven"
    let first = match w {
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" => 20,
        _ => return None,
    };
    let next = word(tokens, i + 1)?;
    if next == "hundred" {
        return Some((first * 100, 2));
    }
    // Second half must be oh+unit, a teen, or tens[-unit] — not a
    // lone unit, so "twenty seven" alone never becomes 2027.
    let (second, consumed) = under_100_at(tokens, i + 1)?;
    if consumed == 1 && second < 10 {
        return None;
    }
    Some((first * 100 + second, 1 + consumed))
}

fn valid_date(year: u32, month: u32, day: u32) -> bool {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    (1..=days).contains(&day)
}

fn try_date(text: &str, tokens: &[Token], i: usize) -> Option<(usize, String)> {
    // Month first: "January 1, 2027", "January first twenty twenty seven"
    if let Some(m) = month(&tokens[i].lower) {
        if let Some((day, dc)) = day_at(tokens, i + 1) {
            if let Some((year, yc)) = year_at(tokens, i + 1 + dc) {
                let consumed = 1 + dc + yc;
                if soft_span(text, tokens, i, consumed) && valid_date(year, m, day) {
                    return Some((consumed, format!("{year:04}-{m:02}-{day:02}")));
                }
            }
        }
        return None;
    }
    // Day first: "1 January 2027", "first of January 2027"
    let (day, dc) = day_at(tokens, i)?;
    let mut j = i + dc;
    if word(tokens, j) == Some("of") {
        j += 1;
    }
    let m = month(word(tokens, j)?)?;
    let (year, yc) = year_at(tokens, j + 1)?;
    let consumed = j + 1 + yc - i;
    if soft_span(text, tokens, i, consumed) && valid_date(year, m, day) {
        return Some((consumed, format!("{year:04}-{m:02}-{day:02}")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::format_numbers;

    #[test]
    fn phone_digit_runs() {
        assert_eq!(
            format_numbers("zero seven seven one two three four five six seven"),
            "077 123 4567"
        );
        assert_eq!(
            format_numbers("call zero seven seven one two three four five six seven please"),
            "call 077 123 4567 please"
        );
        // Sinhala digit words.
        assert_eq!(
            format_numbers("බිංදුව හත හත එක දෙක තුන හතර පහ හය හත"),
            "077 123 4567"
        );
        // "oh" for zero, double/triple inside a run.
        assert_eq!(
            format_numbers("oh double seven one two three four five six seven"),
            "077 123 4567"
        );
        assert_eq!(format_numbers("triple seven one two three"), "777123");
        // 9 digits: plain, no phone grouping. 5 digits: plain.
        assert_eq!(
            format_numbers("seven seven one two three four five six seven"),
            "771234567"
        );
        assert_eq!(format_numbers("one two three four five"), "12345");
    }

    #[test]
    fn short_runs_and_sentences_untouched() {
        assert_eq!(format_numbers("one of the best"), "one of the best");
        assert_eq!(format_numbers("one two three four"), "one two three four");
        assert_eq!(format_numbers("double seven"), "double seven");
        assert_eq!(
            format_numbers("මට එකක් ඕන, දෙකක් නෙමෙයි"),
            "මට එකක් ඕන, දෙකක් නෙමෙයි"
        );
        // A run never reaches across a full stop.
        assert_eq!(
            format_numbers("one two three four. five six seven eight nine"),
            "one two three four. 56789"
        );
    }

    #[test]
    fn percent() {
        assert_eq!(format_numbers("50 percent"), "50%");
        assert_eq!(format_numbers("50 ප්‍රතිශතය"), "50%");
        assert_eq!(format_numbers("battery is 87.5 percent now"), "battery is 87.5% now");
        assert_eq!(format_numbers("සියයට 50"), "50%");
        assert_eq!(format_numbers("percent"), "percent");
    }

    #[test]
    fn money() {
        assert_eq!(format_numbers("රුපියල් 5000"), "Rs. 5,000");
        assert_eq!(format_numbers("5000 rupees"), "Rs. 5,000");
        assert_eq!(format_numbers("rs 5000"), "Rs. 5,000");
        assert_eq!(format_numbers("Rs. 1250000"), "Rs. 1,250,000");
        assert_eq!(format_numbers("5000 රුපියල්"), "Rs. 5,000");
        assert_eq!(format_numbers("only rs 500 left"), "only Rs. 500 left");
        assert_eq!(format_numbers("rupees"), "rupees");
    }

    #[test]
    fn dates() {
        assert_eq!(format_numbers("1 January 2027"), "2027-01-01");
        assert_eq!(format_numbers("January 1, 2027"), "2027-01-01");
        assert_eq!(
            format_numbers("January first twenty twenty seven"),
            "2027-01-01"
        );
        assert_eq!(format_numbers("first of January 2027"), "2027-01-01");
        assert_eq!(
            format_numbers("meet on 23rd December two thousand twenty six ok"),
            "meet on 2026-12-23 ok"
        );
        assert_eq!(
            format_numbers("born March twenty first nineteen ninety nine"),
            "born 1999-03-21"
        );
        assert_eq!(
            format_numbers("January 1 two thousand and seven"),
            "2007-01-01"
        );
        assert_eq!(format_numbers("29 February 2028"), "2028-02-29");
    }

    #[test]
    fn dates_without_year_or_invalid_untouched() {
        assert_eq!(format_numbers("1 January"), "1 January");
        assert_eq!(format_numbers("January first"), "January first");
        assert_eq!(format_numbers("May I go"), "May I go");
        assert_eq!(format_numbers("29 February 2027"), "29 February 2027");
        assert_eq!(format_numbers("31 April 2027"), "31 April 2027");
        // Bare "twenty seven" is not treated as a year.
        assert_eq!(
            format_numbers("January first twenty seven people came"),
            "January first twenty seven people came"
        );
    }

    #[test]
    fn idempotent_and_mixed() {
        let once = format_numbers(
            "zero seven seven one two three four five six seven, 50 percent, රුපියල් 5000, January first twenty twenty seven",
        );
        assert_eq!(once, "077 123 4567, 50%, Rs. 5,000, 2027-01-01");
        assert_eq!(format_numbers(&once), once);
        assert_eq!(format_numbers(""), "");
        assert_eq!(format_numbers("හරි මචං"), "හරි මචං");
    }
}
