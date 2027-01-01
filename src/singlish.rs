//! Full Sinhala Unicode -> Latin ("Singlish") transliteration.
//!
//! Scheme (how Sri Lankans actually type Singlish, not ISO 15919):
//! - consonants carry an inherent "a" (ක = ka), replaced by a vowel
//!   sign (කි = ki) or dropped by hal kirima ් (ක් = k), so clusters
//!   fall out naturally: ක්‍රමය = k + ra + ma + ya = "kramaya".
//! - long vowels are doubled where Singlish doubles them: ආ = aa,
//!   ඊ/ී = ee, ඌ/ඕ (independent) = oo — but the long signs ූ/ෝ are
//!   written single, as typed: ස්තූතියි = "sthuthiyi",
//!   ආයුබෝවන් = "aayubowan", while ඕන = "oona". Word-final ා also
//!   shortens (එනවා = "enawa", කියලා = "kiyala", අම්මා = "amma"),
//!   while internal ා stays long (කාමරය = "kaamaraya").
//! - ඒ/ේ = e (ඒක = eka), ඇ/ැ = a, ඈ/ෑ = aa, ඓ/ෛ = ai, ඖ/ෞ = au,
//!   ඍ/ෘ = ru.
//! - ං (anusvara) = n, ඃ (visarga) = h, ZWJ/ZWNJ are skipped.
//! - Anything that is not Sinhala (Latin, digits, punctuation, emoji)
//!   passes through unchanged, so mixed dictation works:
//!   "මම meeting එකට යනවා" -> "mama meeting ekata yanawa".

/// Transliterate Sinhala script in `text` to Latin Singlish.
pub fn to_singlish(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(base) = consonant(ch) {
            // Look past joiners for the sign that decides the vowel:
            // "ක්‍ර" is ක + ් + ZWJ + ර, hal first, so this only matters
            // for stray joiners, but it keeps clusters robust.
            let mut j = i + 1;
            while j < chars.len() && is_joiner(chars[j]) {
                j += 1;
            }
            match chars.get(j) {
                // Hal kirima: drop the inherent vowel entirely.
                Some('\u{0dca}') => {
                    out.push_str(base);
                    i = j + 1;
                }
                Some(&sign) if vowel_sign(sign).is_some() => {
                    // Decomposed two-part signs (ෙ + ා = ො, ේ + ා = ෝ,
                    // ෙ + ෟ = ෞ) occasionally arrive uncomposed.
                    let next = chars.get(j + 1).copied();
                    let (vowel, consumed) = match (sign, next) {
                        ('\u{0dd9}', Some('\u{0dcf}')) => ("o", 2),
                        ('\u{0dda}', Some('\u{0dcf}')) => ("o", 2),
                        ('\u{0dd9}', Some('\u{0ddf}')) => ("au", 2),
                        // Word-final ා shortens: එනවා = enawa (not
                        // enawaa), but කාමරය = kaamaraya keeps it long.
                        ('\u{0dcf}', following)
                            if !following.is_some_and(|c| {
                                ('\u{0d80}'..='\u{0dff}').contains(&c) || is_joiner(c)
                            }) =>
                        {
                            ("a", 1)
                        }
                        _ => (vowel_sign(sign).unwrap(), 1),
                    };
                    out.push_str(base);
                    out.push_str(vowel);
                    i = j + consumed;
                }
                _ => {
                    out.push_str(base);
                    out.push('a');
                    i += 1;
                }
            }
        } else if let Some(vowel) = independent_vowel(ch) {
            out.push_str(vowel);
            i += 1;
        } else {
            match ch {
                // Anusvara / candrabindu, visarga.
                '\u{0d82}' | '\u{0d81}' => out.push('n'),
                '\u{0d83}' => out.push('h'),
                // Joiners and stray signs carry no sound of their own.
                c if is_joiner(c) => {}
                // A vowel sign or hal with no consonant before it
                // (shouldn't happen in well-formed text): emit its
                // vowel rather than leaking the raw sign.
                c if vowel_sign(c).is_some() => out.push_str(vowel_sign(c).unwrap()),
                '\u{0dca}' => {}
                // Sinhala lith digits.
                '\u{0de6}'..='\u{0def}' => {
                    out.push(char::from_digit(ch as u32 - 0x0de6, 10).unwrap())
                }
                // Everything else (Latin, digits, spaces, punctuation)
                // passes through untouched.
                c => out.push(c),
            }
            i += 1;
        }
    }
    out
}

fn is_joiner(ch: char) -> bool {
    ch == '\u{200d}' || ch == '\u{200c}'
}

/// Consonant base (without its inherent "a").
fn consonant(ch: char) -> Option<&'static str> {
    Some(match ch {
        'ක' => "k",
        'ඛ' => "kh",
        'ග' => "g",
        'ඝ' => "gh",
        '\u{0d99}' => "ng", // ඙
        'ඞ' => "ng",
        'ඟ' => "nng",
        'ච' => "ch",
        'ඡ' => "ch",
        'ජ' => "j",
        'ඣ' => "jh",
        'ඤ' => "gn",
        'ඥ' => "gn",
        'ඦ' => "nj",
        'ට' => "t",
        'ඨ' => "th",
        'ඩ' => "d",
        'ඪ' => "dh",
        'ණ' => "n",
        'ඬ' => "nd",
        'ත' => "th",
        'ථ' => "th",
        'ද' => "d",
        'ධ' => "dh",
        'න' => "n",
        'ඳ' => "nd",
        'ප' => "p",
        'ඵ' => "ph",
        'බ' => "b",
        'භ' => "bh",
        'ම' => "m",
        'ඹ' => "mb",
        'ය' => "y",
        'ර' => "r",
        'ල' => "l",
        'ව' => "w",
        'ශ' => "sh",
        'ෂ' => "sh",
        'ස' => "s",
        'හ' => "h",
        'ළ' => "l",
        'ෆ' => "f",
        _ => return None,
    })
}

fn independent_vowel(ch: char) -> Option<&'static str> {
    Some(match ch {
        'අ' => "a",
        'ආ' => "aa",
        'ඇ' => "a",
        'ඈ' => "aa",
        'ඉ' => "i",
        'ඊ' => "ee",
        'උ' => "u",
        'ඌ' => "oo",
        'ඍ' => "ru",
        'ඎ' => "ru",
        'ඏ' => "lu",
        'ඐ' => "lu",
        'එ' => "e",
        'ඒ' => "e",
        'ඓ' => "ai",
        'ඔ' => "o",
        'ඕ' => "oo",
        'ඖ' => "au",
        _ => return None,
    })
}

/// Vowel sign -> the vowel that replaces the inherent "a".
/// Note ූ = "u" and ෝ = "o" (typed Singlish: sthuthiyi, aayubowan),
/// even though independent ඌ/ඕ are "oo" (ඕන = oona).
fn vowel_sign(ch: char) -> Option<&'static str> {
    Some(match ch {
        'ා' => "aa", // U+0DCF
        'ැ' => "a",  // U+0DD0
        'ෑ' => "aa", // U+0DD1
        'ි' => "i",  // U+0DD2
        'ී' => "ee", // U+0DD3
        'ු' => "u",  // U+0DD4
        'ූ' => "u",  // U+0DD6
        'ෘ' => "ru", // U+0DD8
        'ෙ' => "e",  // U+0DD9
        'ේ' => "e",  // U+0DDA
        'ෛ' => "ai", // U+0DDB
        'ො' => "o",  // U+0DDC
        'ෝ' => "o",  // U+0DDD
        'ෞ' => "au", // U+0DDE
        'ෲ' => "ru", // U+0DF2
        'ෳ' => "lu", // U+0DF3
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::to_singlish;

    #[test]
    fn required_words() {
        assert_eq!(to_singlish("මම"), "mama");
        assert_eq!(to_singlish("සිංහල"), "sinhala");
        assert_eq!(to_singlish("කොහොමද"), "kohomada");
        assert_eq!(to_singlish("ස්තූතියි"), "sthuthiyi");
        assert_eq!(to_singlish("ආයුබෝවන්"), "aayubowan");
        assert_eq!(to_singlish("මට ඕන"), "mata oona");
        assert_eq!(to_singlish("හෙට එනවා"), "heta enawa");
        assert_eq!(to_singlish("අලුත්"), "aluth");
        assert_eq!(to_singlish("ක්‍රමය"), "kramaya");
        assert_eq!(to_singlish("එක"), "eka");
    }

    #[test]
    fn mixed_sinhala_and_latin() {
        assert_eq!(
            to_singlish("මම meeting එකට යනවා"),
            "mama meeting ekata yanawa"
        );
        // Latin, digits and punctuation pass through untouched.
        assert_eq!(to_singlish("හරි, 077 call කරන්න!"), "hari, 077 call karanna!");
        assert_eq!(to_singlish(""), "");
        assert_eq!(to_singlish("hello world"), "hello world");
    }

    #[test]
    fn clusters_and_hal() {
        // ර්‍ය = r + ya (hal + ZWJ + ය), as in කාර්යය.
        assert_eq!(to_singlish("කාර්යය"), "kaaryaya");
        assert_eq!(to_singlish("ර්‍ය"), "rya");
        // ක්‍ර cluster, ශ්‍ර cluster, final hal.
        assert_eq!(to_singlish("ක්‍රමය"), "kramaya");
        assert_eq!(to_singlish("ශ්‍රී"), "shree");
        assert_eq!(to_singlish("අලුත්"), "aluth");
        assert_eq!(to_singlish("වන්"), "wan");
    }

    #[test]
    fn vowel_signs() {
        // කැ කෑ කි කී කු කූ කෘ කෙ කේ කෛ කො කෝ කෞ
        assert_eq!(
            to_singlish("කැ කෑ කි කී කු කූ කෘ කෙ කේ කෛ කො කෝ කෞ"),
            "ka kaa ki kee ku ku kru ke ke kai ko ko kau"
        );
        // ා is long inside a word, short word-finally.
        assert_eq!(to_singlish("කාමරය"), "kaamaraya");
        assert_eq!(to_singlish("එනවා"), "enawa");
        assert_eq!(to_singlish("අම්මා"), "amma");
    }

    #[test]
    fn independent_vowels() {
        // අ ආ ඇ ඈ ඉ ඊ උ ඌ ඍ එ ඒ ඓ ඔ ඕ ඖ
        assert_eq!(
            to_singlish("අ ආ ඇ ඈ ඉ ඊ උ ඌ ඍ එ ඒ ඓ ඔ ඕ ඖ"),
            "a aa a aa i ee u oo ru e e ai o oo au"
        );
    }

    #[test]
    fn consonant_table() {
        // Each consonant with its inherent "a".
        assert_eq!(
            to_singlish("ක ඛ ග ඝ ඙ ඟ ඞ ච ඡ ජ ඣ ඤ ට ඨ ඩ ඪ ණ ත ථ ද ධ න ප ඵ බ භ ම ය ර ල ව ශ ෂ ස හ ළ ෆ"),
            "ka kha ga gha nga nnga nga cha cha ja jha gna ta tha da dha na tha tha da dha na pa pha ba bha ma ya ra la wa sha sha sa ha la fa"
        );
    }

    #[test]
    fn anusvara_visarga_and_joiners() {
        assert_eq!(to_singlish("සිංහල"), "sinhala"); // ං -> n
        assert_eq!(to_singlish("දුඃඛය"), "duhkhaya"); // ඃ -> h
        // ZWNJ inside a word is skipped, not leaked.
        assert_eq!(to_singlish("ම\u{200c}ම"), "mama");
    }

    #[test]
    fn everyday_sentences() {
        assert_eq!(to_singlish("ඔයා කොහොමද"), "oya kohomada");
        assert_eq!(to_singlish("මේක හොඳයි"), "meka hondayi");
        assert_eq!(to_singlish("කියලා"), "kiyala");
        assert_eq!(to_singlish("නෑ"), "naa");
        assert_eq!(to_singlish("ඔව්"), "ow");
    }
}
