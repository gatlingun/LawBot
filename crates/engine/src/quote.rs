//! Finds a quote on a page. This is plain code: no model takes part.
//!
//! PDF text has odd line breaks, ligatures, curly quotes and words split across
//! lines. The comparison ignores case and those differences, but spaces and
//! hyphens between characters count: "section 10-5" is not "section 105".
//!
//! A word split across lines, such as "negli- gence", matches with or without
//! its hyphen, because the page doesn't say which was meant.
//!
//! A match must start and end at word edges, so "able to pay" never matches
//! inside "unable", "un- able" or "non-able".

/// A match as byte offsets into the page text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Char(char),
    Space,
    /// Joins what is on either side, as in "non-delegable" or "10-5".
    Hyphen,
    /// Separates phrases, as in "the court - which".
    Dash,
    /// A hyphen and a line break inside a word.
    Break,
}
use Kind::*;

impl Kind {
    fn is_dash(self) -> bool {
        matches!(self, Hyphen | Dash | Break)
    }
    fn is(self, test: fn(char) -> bool) -> bool {
        matches!(self, Char(c) if test(c))
    }
}

struct Item {
    kind: Kind,
    start: usize,
    end: usize,
}

fn digit(c: char) -> bool {
    c.is_numeric()
}
/// Marks that may gain or lose a space beside them in PDF text.
fn loose(c: char) -> bool {
    matches!(c, '\'' | '"' | '(' | ')' | '[' | ']')
}
fn dash(c: char) -> bool {
    matches!(c, '-' | '\u{00AD}' | '\u{2010}'..='\u{2015}' | '\u{2212}')
}
fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200D}' | '\u{FEFF}')
}

fn fold(s: &str) -> Vec<Item> {
    let chars: Vec<(usize, char)> = s.char_indices().filter(|(_, c)| !invisible(*c)).collect();
    let at = |i: usize| chars.get(i).map(|(_, c)| *c);
    let mut out: Vec<Item> = vec![];
    let mut i = 0;
    while i < chars.len() {
        let (start, c) = chars[i];
        let mut next = i + 1;
        let mut push = |kind, last: usize| {
            let (b, c) = chars[last];
            out.push(Item {
                kind,
                start,
                end: b + c.len_utf8(),
            });
        };
        if c.is_whitespace() {
            while at(next).is_some_and(char::is_whitespace) {
                next += 1;
            }
            push(Space, next - 1);
        } else if dash(c) {
            while at(next).is_some_and(dash) {
                next += 1;
            }
            let (last, single) = (next - 1, next == i + 1);
            while at(next).is_some_and(char::is_whitespace) {
                next += 1;
            }
            let before = i.checked_sub(1).and_then(at);
            let after = at(next);
            let spaced = next > last + 1;
            let open = before.is_none_or(char::is_whitespace);
            let long = !single || matches!(c, '\u{2014}' | '\u{2015}');
            let in_word =
                before.is_some_and(char::is_alphabetic) && after.is_some_and(char::is_alphabetic);
            if c == '\u{00AD}' && single && !spaced {
                // A soft hyphen in the middle of a line is invisible.
            } else if !long && spaced && in_word {
                push(Break, last);
            } else if long || (open && (spaced || !after.is_some_and(digit))) {
                push(Dash, last);
            } else {
                push(Hyphen, last);
            }
        } else {
            match c {
                '\u{2018}' | '\u{2019}' | '\u{201A}' | '`' => push(Char('\''), i),
                '\u{201C}' | '\u{201D}' | '\u{201E}' => push(Char('"'), i),
                'ﬀ' => "ff".chars().for_each(|x| push(Char(x), i)),
                'ﬁ' => "fi".chars().for_each(|x| push(Char(x), i)),
                'ﬂ' => "fl".chars().for_each(|x| push(Char(x), i)),
                'ﬃ' => "ffi".chars().for_each(|x| push(Char(x), i)),
                'ﬄ' => "ffl".chars().for_each(|x| push(Char(x), i)),
                c => c.to_lowercase().for_each(|x| push(Char(x), i)),
            }
        }
        i = next;
    }
    // Spaces beside dashes, quotation marks and brackets carry no meaning.
    let soft = |k: Kind| k.is_dash() || k.is(loose);
    let keep: Vec<bool> = (0..out.len())
        .map(|i| {
            out[i].kind != Space
                || !(i > 0 && soft(out[i - 1].kind) || out.get(i + 1).is_some_and(|n| soft(n.kind)))
        })
        .collect();
    let mut keep = keep.into_iter();
    out.retain(|_| keep.next().unwrap_or(true));
    out
}

/// Where a match that starts at `from` ends.
fn match_at(page: &[Item], from: usize, quote: &[Item]) -> Option<usize> {
    let (mut p, mut q) = (from, 0);
    while q < quote.len() {
        let (a, b) = (page.get(p)?.kind, quote[q].kind);
        if a == b || (a.is_dash() && b.is_dash()) {
            q += 1;
        } else if a != Break || p == from {
            return None;
        }
        p += 1;
    }
    Some(p)
}

/// Whether the page's word or number carries on past the edge of a match.
/// `beyond` is the next item outward and `further` the one after it.
fn cut(edge: Kind, beyond: Option<Kind>, further: Option<Kind>) -> bool {
    let Some(beyond) = beyond else { return false };
    if !edge.is(char::is_alphanumeric) {
        return false;
    }
    beyond.is(char::is_alphanumeric)
        || matches!(beyond, Hyphen | Break)
        // "500" is not a quote of "1,500".
        || (edge.is(digit)
            && beyond.is(|c| matches!(c, ',' | '.'))
            && further.is_some_and(|k| k.is(digit)))
}

/// A word or two can be found almost anywhere, so it shows nothing.
pub fn too_short(quote: &str) -> bool {
    let words = quote
        .split_whitespace()
        .filter(|w| w.contains(char::is_alphanumeric))
        .count();
    // The character count is for languages written without spaces.
    words < 3 && quote.chars().filter(|c| c.is_alphanumeric()).count() < 20
}

pub fn find(page: &str, quote: &str) -> Option<Span> {
    if too_short(quote) {
        return None;
    }
    let quote = fold(quote.trim());
    let page = fold(page);
    let (first, last) = (quote.first()?.kind, quote.last()?.kind);
    let kind = |i: Option<usize>| i.and_then(|i| page.get(i)).map(|x| x.kind);
    (0..page.len()).find_map(|i| {
        let end = match_at(&page, i, &quote)?;
        let clean = !cut(first, kind(i.checked_sub(1)), kind(i.checked_sub(2)))
            && !cut(last, kind(Some(end)), kind(Some(end + 1)));
        clean.then(|| Span {
            start: page[i].start,
            end: page[end - 1].end,
        })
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
        for quote in [
            "the shop's own negligence. This one does not.",
            "the shop's own negli- gence. This one does not.",
            "the shop's own negli-gence. This one does not.",
        ] {
            assert_eq!(
                hit(page, quote),
                Some("the shop\u{2019}s own negli-\n   gence. This one does\nnot.")
            );
        }
        assert!(hit("a con\u{FB02}ict of of\u{FB01}ce", "conflict of office").is_some());
        assert!(hit("own negli\u{AD}gence here", "own negligence here").is_some());
        assert!(
            hit(
                "rule ( the \u{201C} test \u{201D} ) applies",
                "(the \"test\") applies"
            )
            .is_some()
        );
    }

    #[test]
    fn dashes_match_in_any_style() {
        let page = "The court\u{2014}which sat in May \u{2013} ruled for a well\u{2011}known firm.";
        assert!(hit(page, "The court - which sat in May - ruled").is_some());
        assert!(hit(page, "which sat in May").is_some());
        assert!(hit(page, "a well-known firm").is_some());
        assert!(hit("- The release is void.", "The release is void.").is_some());
    }

    #[test]
    fn respects_word_edges() {
        for page in [
            "He was unable to pay.",
            "He was un- able to pay.",
            "He was un-\nable to pay.",
            "He was un\u{AD}able to pay.",
            "He was un\u{AD}\nable to pay.",
            "He was not-able to pay.",
        ] {
            assert_eq!(hit(page, "able to pay"), None, "{page}");
        }
        assert_eq!(
            hit("a non-delegable duty of care", "delegable duty of care"),
            None
        );
        assert_eq!(
            hit("they shall pay the long-term debt", "shall pay the long"),
            None
        );
        assert_eq!(
            hit("He was unable to pay. She was able to pay.", "able to pay"),
            Some("able to pay")
        );
    }

    #[test]
    fn rejects_changed_spaces_hyphens_and_numbers() {
        for (page, quote) in [
            ("under section 10-5 of the Act", "section 105 of the Act"),
            ("under section 105 of the Act", "section 10-5 of the Act"),
            ("under section 10-\n5 of the Act", "section 105 of the Act"),
            (
                "The parties re-signed the lease.",
                "The parties resigned the lease.",
            ),
            ("It is now here stated.", "It is nowhere stated."),
            ("damages of $1,500 per day", "500 per day"),
            ("an award of $500,000 in total", "an award of $500"),
            ("a change of -5% per year", "5% per year"),
        ] {
            assert_eq!(hit(page, quote), None, "{page}");
        }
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

    #[test]
    fn rejects_quotes_too_short_to_show_anything() {
        let page = "The release of the shop is void.";
        for quote in ["the", "The release", "of - the"] {
            assert_eq!(hit(page, quote), None, "{quote}");
        }
        assert!(hit(page, "release is void").is_none());
        assert!(hit(page, "shop is void").is_some());
    }
}
