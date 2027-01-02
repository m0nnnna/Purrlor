//! The words someone wants to hear of, looked for in what is said (`docs/protocol.md`, "What one hears of").

/// Whether any of these words or phrases is in a text by itself, whatever its capitals. In a word `*` stands for any letters and
/// `?` for one. Takes one walk through the text for each, however the word is made.
pub fn any(words: &[String], text: &str) -> bool {
    if words.is_empty() || text.is_empty() {
        return false;
    }
    let text: Vec<char> = text.chars().flat_map(char::to_lowercase).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    words.iter().any(|word| is_in(&word.chars().flat_map(char::to_lowercase).collect::<Vec<_>>(), &text))
}

fn is_in(word: &[char], text: &[char]) -> bool {
    // A bit for each place in the word that could be next.
    if word.is_empty() || word.len() >= 128 {
        return false;
    }
    let end = 1_u128 << word.len();
    // A `*` can also be nothing.
    let skip = |mut at: u128| {
        for (place, c) in word.iter().enumerate() {
            if *c == '*' && at & (1 << place) != 0 {
                at |= 1 << (place + 1);
            }
        }
        at
    };
    let (first, mut at) = (skip(1), 0_u128);
    // Something like "c++" begins and ends with what isn't a letter, so there only its own kind has to stop.
    let (opens, closes) = (word[0].is_alphanumeric(), word[word.len() - 1].is_alphanumeric());
    for (place, c) in text.iter().enumerate() {
        if !opens || place == 0 || !text[place - 1].is_alphanumeric() {
            at |= first;
        }
        if at == 0 {
            continue;
        }
        let mut next = 0;
        let mut left = at & !end;
        while left != 0 {
            let here = left.trailing_zeros() as usize;
            left &= left - 1;
            match word[here] {
                '*' if *c != ' ' => next |= 1 << here,
                '?' if *c != ' ' => next |= 1 << (here + 1),
                same if same == *c => next |= 1 << (here + 1),
                _ => {}
            }
        }
        at = skip(next);
        if at & end != 0 && (!closes || text.get(place + 1).is_none_or(|next| !next.is_alphanumeric())) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(word: &str, text: &str) -> bool {
        any(&[word.to_owned()], text)
    }

    #[test]
    fn whole_words_only() {
        assert!(has("cat", "A CAT, asleep"));
        assert!(has("Cat", "cat"));
        assert!(!has("cat", "concatenate"));
        assert!(!has("cat", "cats"));
        assert!(!has("cat", ""));
        assert!(has("fix cat", "please fix\ncat"));
        assert!(has("katze", "Die Katze!"));
        assert!(has("ÉTÉ", "l'été"));
    }

    #[test]
    fn with_wildcards() {
        assert!(has("cat*", "cats"));
        assert!(has("cat*", "cat"));
        assert!(has("c?t", "the cut"));
        assert!(!has("c?t", "ct"));
        assert!(!has("a*b", "a b"));
        assert!(has("*cat*", "concatenate"));
        assert!(has("c++", "I like C++ a lot"));
        assert!(!has("", "anything"));
    }

    #[test]
    fn stays_quick() {
        let word = "*a".repeat(25);
        let text = "a".repeat(10_000) + "b";
        let start = std::time::Instant::now();
        assert!(!has(&word, &text));
        assert!(start.elapsed().as_secs() < 2);
    }
}
