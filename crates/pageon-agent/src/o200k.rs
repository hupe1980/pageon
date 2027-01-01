//! Count ordinary tokens from tiktoken-rs's split pattern and merge ranks.
//! The table is read directly from the binary. Never build a runtime vocabulary.
use super::token_hash::{SIZE, slot};
use std::{cmp::Reverse, collections::BinaryHeap, sync::OnceLock};

fn word(table: &[u8], i: usize) -> usize {
    let i = i * 4;
    u32::from_le_bytes([table[i], table[i + 1], table[i + 2], table[i + 3]]) as usize
}

fn rank(piece: &[u8]) -> Option<usize> {
    const SLOTS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/slots"));
    const OFFSETS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/offsets"));
    const BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tokens"));
    let mut i = slot(piece);
    loop {
        let r = word(SLOTS, i).checked_sub(1)?;
        if piece == &BYTES[word(OFFSETS, r)..word(OFFSETS, r + 1)] {
            return Some(r);
        }
        i = (i + 1) % SIZE;
    }
}

fn piece_count(bytes: &[u8]) -> usize {
    let n = bytes.len();
    if n == 1 || rank(bytes).is_some() {
        return 1;
    }
    // Linked byte boundaries let a merge invalidate only its two neighbors.
    // Rank ties go to the leftmost pair. Stale queue entries are harmless.
    let mut edges: Vec<_> = (0..=n).map(|i| (i.wrapping_sub(1), i + 1)).collect();
    let mut queue = BinaryHeap::new();
    let offer = |edges: &[(usize, usize)], i: usize, queue: &mut BinaryHeap<_>| {
        if i < n && edges[i].1 < n {
            let mid = edges[i].1;
            let end = edges[mid].1;
            if let Some(r) = rank(&bytes[i..end]) {
                queue.push(Reverse((r, i, mid, end)))
            }
        }
    };
    for i in 0..n {
        offer(&edges, i, &mut queue);
    }
    let mut count = n;
    while let Some(Reverse((_, start, mid, end))) = queue.pop() {
        if edges[start].1 != mid || edges[mid].1 != end {
            continue;
        }
        edges[start].1 = end;
        edges[end].0 = start;
        edges[mid].1 = n + 1;
        count -= 1;
        offer(&edges, edges[start].0, &mut queue);
        offer(&edges, start, &mut queue);
    }
    count
}

/// Whether [`ascii_piece_len`] knows the byte.
fn plain(b: u8) -> bool {
    matches!(b, b' '..=b'~' | b'\n' | b'\r' | b'\t')
}

fn breaks(b: u8) -> bool {
    matches!(b, b'\n' | b'\r')
}

/// First o200k match on a nonempty text of [`plain`] bytes.
/// A non-alphanumeric prefix can attach to a word, and a contraction ends one. Only a space can
/// attach to punctuation, which takes the line breaks after it. A run of blanks goes up to its
/// last line break; without one its last blank is left for the next match.
fn ascii_piece_len(s: &[u8]) -> usize {
    let first = s[0];
    if first.is_ascii_digit() {
        return s.iter().take(3).take_while(|b| b.is_ascii_digit()).count();
    }
    let mut end = usize::from(!first.is_ascii_alphanumeric() && !breaks(first));
    if s.get(end).is_some_and(u8::is_ascii_alphabetic) {
        while s.get(end).is_some_and(u8::is_ascii_uppercase) {
            end += 1;
        }
        while s.get(end).is_some_and(u8::is_ascii_lowercase) {
            end += 1;
        }
        return end + contraction(&s[end..]);
    }
    let blanks = s.iter().take_while(|b| b.is_ascii_whitespace()).count();
    if blanks > 0 && !(first == b' ' && s.get(1).is_some_and(u8::is_ascii_punctuation)) {
        return match s[..blanks].iter().rposition(|&b| breaks(b)) {
            Some(last) => last + 1,
            None => blanks - usize::from(blanks > 1 && blanks < s.len()),
        };
    }
    while s.get(end).is_some_and(u8::is_ascii_punctuation) {
        end += 1;
    }
    while s.get(end).is_some_and(|&b| breaks(b) || b == b'/') {
        end += 1;
    }
    end
}

/// The length of `'s`, `'t`, `'re`, `'ve`, `'m`, `'ll` or `'d` at the start of `s`.
fn contraction(s: &[u8]) -> usize {
    let at = |i: usize| s.get(i).map(u8::to_ascii_lowercase);
    match (at(0), at(1), at(2)) {
        (Some(b'\''), Some(b's' | b't' | b'm' | b'd'), _) => 2,
        (Some(b'\''), Some(b'r' | b'v'), Some(b'e')) | (Some(b'\''), Some(b'l'), Some(b'l')) => 3,
        _ => 0,
    }
}

/// The length of the lines at the start of `text` that no match crosses the end of: a match takes
/// line breaks, the blanks between them, and a slash after them.
fn lines_len(text: &str) -> usize {
    let mut from = 0;
    while let Some(i) = text[from..].find('\n') {
        from += i + 1;
        let next = text[from..]
            .chars()
            .find(|&c| !c.is_whitespace() || c == '\n' || c == '\r');
        if !matches!(next, Some('\n' | '\r')) && !text[from..].starts_with('/') {
            return from;
        }
    }
    text.len()
}

pub(crate) fn count(text: &str) -> usize {
    let (mut rest, mut total) = (text, 0);
    while !rest.is_empty() {
        let (lines, tail) = rest.split_at(lines_len(rest));
        total += count_lines(lines);
        rest = tail;
    }
    total
}

fn count_lines(text: &str) -> usize {
    if text.bytes().all(plain) {
        let mut rest = text.as_bytes();
        let mut total = 0;
        while !rest.is_empty() {
            let (piece, tail) = rest.split_at(ascii_piece_len(rest));
            total += piece_count(piece);
            rest = tail;
        }
        return total;
    }
    static RE: OnceLock<fancy_regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        fancy_regex::Regex::new(include_str!(concat!(env!("OUT_DIR"), "/pattern")))
            .unwrap_or_else(|e| panic!("invalid o200k pattern: {e}"))
    });
    re.find_iter(text)
        .map(|m| m.map_or_else(|_| text.len(), |m| piece_count(m.as_str().as_bytes())))
        .sum()
}

#[test]
fn matches_reference() {
    let bpe = tiktoken_rs::o200k_base().unwrap_or_else(|e| panic!("{e}"));
    let check = |s: &str| assert_eq!(count(s), bpe.encode_ordinary(s).len(), "{s:?}");
    for s in [
        "hello",
        "مرحبا",
        "漢字",
        "👩‍💻",
        "\r\n \n",
        "!",
        "aaa",
        "'re",
        "<|endoftext|>",
    ] {
        check(&s.repeat(512));
    }
    let mut seed = 17u32;
    let alphabet: Vec<_> = "AZabcd é\t🧡\n\r/国字مرحبا9! ’_'\u{a0}".chars().collect();
    for i in 0..10000 {
        let s: String = (0..i % 64)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                alphabet[seed as usize % alphabet.len()]
            })
            .collect();
        check(&s);
    }
}

#[test]
fn ascii_boundaries_match_reference() {
    let pattern = fancy_regex::Regex::new(tiktoken_rs::O200K_BASE_PAT_STR).unwrap();
    let check = |text: &str| {
        let mut rest = text.as_bytes();
        for m in pattern.find_iter(text) {
            let expected = m.unwrap().as_str().as_bytes();
            let (piece, tail) = rest.split_at(ascii_piece_len(rest));
            assert_eq!(piece, expected, "{text:?}");
            rest = tail;
        }
        assert!(rest.is_empty());
    };
    // Every ordering of letter cases, digits, punctuation, blanks and line breaks through length
    // five.
    let kinds = b"Aa0!/ \t\n\r'";
    for n in 1..=5 {
        for mut i in 0..kinds.len().pow(n) {
            let mut s = String::new();
            for _ in 0..n {
                s.push(char::from(kinds[i % kinds.len()]));
                i /= kinds.len();
            }
            check(&s);
        }
    }
    for c in [
        "'s", "'T", "'re", "'Ve", "'m", "'LL", "'d", "'x", "'l", "'r",
    ] {
        check(&format!("we{c} {c} WE{c}{c}s"));
    }
    check("   XMLParser123456789   HTTP2://a.b/   ");
}
