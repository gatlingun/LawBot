//! Finds a quote on a page. This is plain code: no model takes part.
//!
//! PDF text has odd line breaks, hyphenation, ligatures and curly quotes, so
//! the comparison ignores case, spacing and dashes. A match must start and end
//! at word edges, so "able to pay" never matches inside "unable to pay".

/// A match as byte offsets into the page text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

struct Folded {
    text: Vec<char>,
    /// Byte range in the original for each folded character.
    at: Vec<(usize, usize)>,
}

fn fold(s: &str) -> Folded {
    let mut f = Folded {
        text: vec![],
        at: vec![],
    };
    for (i, c) in s.char_indices() {
        let end = i + c.len_utf8();
        let mut push = |x: char| {
            f.text.push(x);
            f.at.push((i, end));
        };
        match c {
            c if c.is_whitespace() => {}
            '-' | '\u{00AD}' | '\u{2010}'..='\u{2015}' | '\u{2212}' => {}
            '\u{200B}'..='\u{200D}' | '\u{FEFF}' => {}
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '`' => push('\''),
            '\u{201C}' | '\u{201D}' | '\u{201E}' => push('"'),
            'ﬀ' => "ff".chars().for_each(push),
            'ﬁ' => "fi".chars().for_each(push),
            'ﬂ' => "fl".chars().for_each(push),
            'ﬃ' => "ffi".chars().for_each(push),
            'ﬄ' => "ffl".chars().for_each(push),
            c => c.to_lowercase().for_each(push),
        }
    }
    f
}

pub fn find(page: &str, quote: &str) -> Option<Span> {
    let needle = fold(quote.trim()).text;
    if !needle.iter().any(|c| c.is_alphanumeric()) {
        return None;
    }
    let hay = fold(page);
    if needle.len() > hay.text.len() {
        return None;
    }
    let (first, last) = (needle[0], needle[needle.len() - 1]);
    (0..=hay.text.len() - needle.len()).find_map(|i| {
        if hay.text[i..i + needle.len()] != needle[..] {
            return None;
        }
        let start = hay.at[i].0;
        let end = hay.at[i + needle.len() - 1].1;
        let before = page[..start].chars().next_back();
        let after = page[end..].chars().next();
        let clean = |edge: char, next: Option<char>| {
            !edge.is_alphanumeric() || !next.is_some_and(char::is_alphanumeric)
        };
        (clean(first, before) && clean(last, after)).then_some(Span { start, end })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit<'a>(page: &'a str, quote: &str) -> Option<&'a str> {
        find(page, quote).map(|s| &page[s.start..s.end])
    }

    #[test]
    fn survives_pdf_text() {
        let page = "It covers the shop\u{2019}s own negli-\n   gence. This one does\nnot.";
        assert_eq!(
            hit(page, "the shop's own negligence. This one does not."),
            Some("the shop\u{2019}s own negli-\n   gence. This one does\nnot.")
        );
        assert!(hit("a con\u{FB02}ict of of\u{FB01}ce", "conflict of office").is_some());
    }

    #[test]
    fn respects_word_edges() {
        assert_eq!(hit("He was unable to pay.", "able to pay"), None);
        assert_eq!(
            hit("He was unable to pay. She was able to pay.", "able to pay"),
            Some("able to pay")
        );
    }

    #[test]
    fn rejects_changed_words_and_empty_quotes() {
        assert_eq!(
            hit("The release is not valid.", "The release is valid."),
            None
        );
        assert_eq!(hit("Anything", "  "), None);
        assert_eq!(hit("Wait...", "..."), None);
    }
}
