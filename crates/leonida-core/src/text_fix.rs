//! Safe normalization for English subtitle text loaded from upstream databases:
//! 1. Restores missing ASCII apostrophes in unambiguous contractions (`"There s"` -> `"There's"`).
//! 2. Capitalizes sentence starts (`"no, no, no. people don't"` -> `"No, no, no. People don't"`).

use std::borrow::Cow;

#[inline]
fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'\'' || b == b'-'
}

fn should_join_contraction(stem_lower: &str, suffix: &str) -> bool {
    match suffix {
        "t" => matches!(
            stem_lower,
            "don"
                | "can"
                | "won"
                | "didn"
                | "doesn"
                | "isn"
                | "aren"
                | "wasn"
                | "weren"
                | "haven"
                | "hasn"
                | "hadn"
                | "wouldn"
                | "couldn"
                | "shouldn"
                | "ain"
                | "mustn"
                | "needn"
                | "shan"
                | "mightn"
        ),
        "m" => stem_lower == "i",
        "s" => matches!(
            stem_lower,
            "it" | "that"
                | "there"
                | "here"
                | "what"
                | "who"
                | "where"
                | "when"
                | "why"
                | "how"
                | "he"
                | "she"
                | "let"
                | "everyone"
                | "everybody"
                | "someone"
                | "somebody"
                | "anyone"
                | "anybody"
                | "nobody"
                | "nothing"
                | "something"
                | "anything"
                | "everything"
        ),
        "re" => matches!(stem_lower, "you" | "they" | "we"),
        "ve" => matches!(
            stem_lower,
            "i" | "you" | "we" | "they" | "would" | "could" | "should" | "might" | "must"
        ),
        "ll" => matches!(
            stem_lower,
            "i" | "you" | "we" | "they" | "he" | "she" | "it" | "that" | "there" | "who" | "what"
        ),
        "d" => matches!(
            stem_lower,
            "i" | "you" | "we" | "they" | "he" | "she" | "it" | "that" | "there" | "who"
        ),
        _ => false,
    }
}

fn ends_with_abbreviation(prefix: &str) -> bool {
    let trimmed =
        prefix.trim_end_matches(|c: char| c.is_ascii_whitespace() || c == '"' || c == ')');
    let Some(before_dot) = trimmed.strip_suffix('.') else {
        return false;
    };
    // Skip ellipses ("..." or "..")
    if before_dot.ends_with('.') {
        return true;
    }
    let word = before_dot
        .rsplit(|c: char| !c.is_ascii_alphabetic() && c != '.')
        .next()
        .unwrap_or("");
    matches!(
        word.to_ascii_lowercase().as_str(),
        "mr" | "mrs" | "ms" | "dr" | "st" | "jr" | "sr" | "vs" | "etc" | "e.g" | "i.e"
    )
}

/// Capitalize the first ASCII letter at the start of a line and after sentence-ending punctuation.
/// Skips ellipses and common English abbreviations (`Mr.`, `Dr.`, `etc.`).
pub fn capitalize_sentence_starts(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut cap_next = true;
    let mut saw_ellipsis_start = false;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if cap_next {
            if b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'(' | b'[' | b'-') {
                i += 1;
                continue;
            }
            // Do not capitalize continuation fragments that begin with "..."
            if i == 0 && b == b'.' && bytes.get(i + 1) == Some(&b'.') {
                saw_ellipsis_start = true;
            }
            if saw_ellipsis_start && b == b'.' {
                i += 1;
                continue;
            }
            saw_ellipsis_start = false;
            if b.is_ascii_lowercase() {
                // Only skip initial capitalization if the line literally started with "..."
                let started_ellipsis = text[..i].trim_start().starts_with("..");
                if !started_ellipsis {
                    let buf = out.get_or_insert_with(|| bytes.to_vec());
                    buf[i] = b.to_ascii_uppercase();
                }
                cap_next = false;
            } else if b.is_ascii_alphanumeric() || b >= 0x80 {
                cap_next = false;
            }
        } else if matches!(b, b'.' | b'!' | b'?') {
            let next_is_space = bytes
                .get(i + 1)
                .is_some_and(|n| n.is_ascii_whitespace() || matches!(n, b'"' | b'\'' | b')'));
            if next_is_space {
                let is_abbrev = b == b'.' && ends_with_abbreviation(&text[..=i]);
                if !is_abbrev {
                    cap_next = true;
                }
            }
        }
        i += 1;
    }

    match out {
        Some(buf) => Cow::Owned(String::from_utf8(buf).unwrap_or_else(|_| text.to_owned())),
        None => Cow::Borrowed(text),
    }
}

/// Restore missing apostrophes in unambiguous English contractions and capitalize sentence starts.
/// Returns `Cow::Borrowed` with zero allocations when no repair is needed.
pub fn normalize_english_contractions(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out: Option<String> = None;
    let mut last_copied = 0usize;
    let mut i = 0usize;

    while i < len {
        if !bytes[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let prev_ok = i == 0 || !is_word_char(bytes[i - 1]) && bytes[i - 1] < 0x80;
        let stem_start = i;
        while i < len && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let stem_end = i;
        if !prev_ok {
            continue;
        }

        if i >= len || bytes[i] != b' ' {
            continue;
        }
        let space_idx = i;
        let suf_start = i + 1;
        if suf_start >= len || !bytes[suf_start].is_ascii_lowercase() {
            continue;
        }
        let mut j = suf_start;
        while j < len && bytes[j].is_ascii_lowercase() {
            j += 1;
        }
        let suf_end = j;
        if suf_end - suf_start > 2 {
            continue;
        }
        let next_ok = suf_end == len
            || (!is_word_char(bytes[suf_end])
                && !bytes[suf_end].is_ascii_uppercase()
                && bytes[suf_end] < 0x80);
        if !next_ok {
            continue;
        }

        let suffix = &text[suf_start..suf_end];
        let stem_len = stem_end - stem_start;
        if stem_len == 0 || stem_len > 10 {
            continue;
        }
        let mut lower_buf = [0u8; 10];
        for (dst, &src) in lower_buf[..stem_len]
            .iter_mut()
            .zip(&bytes[stem_start..stem_end])
        {
            *dst = src.to_ascii_lowercase();
        }
        let stem_lower = match std::str::from_utf8(&lower_buf[..stem_len]) {
            Ok(s) => s,
            Err(_) => continue,
        };

        if should_join_contraction(stem_lower, suffix) {
            let buf = out.get_or_insert_with(|| String::with_capacity(len));
            buf.push_str(&text[last_copied..space_idx]);
            buf.push('\'');
            buf.push_str(suffix);
            last_copied = suf_end;
            i = suf_end;
        }
    }

    match out {
        Some(mut buf) => {
            buf.push_str(&text[last_copied..]);
            match capitalize_sentence_starts(&buf) {
                Cow::Borrowed(_) => Cow::Owned(buf),
                Cow::Owned(capped) => Cow::Owned(capped),
            }
        }
        None => capitalize_sentence_starts(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_common_english_contractions_preserving_case() {
        assert_eq!(
            normalize_english_contractions(
                "There s a reason I included my shoe collection in our prenup."
            ),
            "There's a reason I included my shoe collection in our prenup."
        );
        assert_eq!(
            normalize_english_contractions("I m sure we ll see if they re here."),
            "I'm sure we'll see if they're here."
        );
        assert_eq!(
            normalize_english_contractions("Don t tell me he didn t know it s broken!"),
            "Don't tell me he didn't know it's broken!"
        );
        assert_eq!(
            normalize_english_contractions("Can t, won t, ain t, would ve, I d, that s, let s."),
            "Can't, won't, ain't, would've, I'd, that's, let's."
        );
    }

    #[test]
    fn capitalizes_sentence_starts_without_breaking_abbreviations_or_ellipses() {
        assert_eq!(
            normalize_english_contractions("no, no, no. People don t get sympathy."),
            "No, no, no. People don't get sympathy."
        );
        assert_eq!(
            normalize_english_contractions("wait. really? yeah!"),
            "Wait. Really? Yeah!"
        );
        assert_eq!(
            capitalize_sentence_starts("Ask Mr. Vance or Dr. Cruz."),
            "Ask Mr. Vance or Dr. Cruz."
        );
        assert_eq!(
            capitalize_sentence_starts("...and then we left."),
            "...and then we left."
        );
    }

    #[test]
    fn leaves_clean_english_and_foreign_phrases_untouched() {
        for untouched in [
            "For instance, right now I'm in head to toe Dieter Sax couture.",
            "Her waist is all like, mm, all tiny as shit.",
            "Please re-enter your PIN",
            "To re check the map",
            "Doigt d'honneur",
            "Pou m ale",
            "Se ve bien",
            "Show me your I D card",
            "At 8 A M sharp",
            "He stood there",
            "There is nothing left",
        ] {
            assert!(matches!(
                normalize_english_contractions(untouched),
                Cow::Borrowed(s) if s == untouched
            ));
        }
    }
}
