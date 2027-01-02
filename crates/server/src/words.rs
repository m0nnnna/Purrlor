//! Words and phrases a Space doesn't allow. Whole ones are looked for, whatever their case, accents and
//! punctuation: `cat` is in `Cat!` and not in `concatenate`. There are no patterns, so no list can be slow.
use purrlor_protocol::{Code, Failure};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::error::{Error, Result};

/// Its words and nothing else, each with a space on both sides.
fn plain(text: &str) -> String {
    let bare: String = text.nfkd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect();
    let mut plain = String::from(" ");
    for word in bare.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        plain.push_str(word);
        plain.push(' ');
    }
    plain
}

/// Whether there is a word in it that could be looked for.
pub fn is_one(word: &str) -> bool {
    plain(word).len() > 1
}

/// Refuses a text that has one of these in it, and says which.
pub fn check<'a>(words: &[String], texts: impl IntoIterator<Item = &'a str>) -> Result<()> {
    if words.is_empty() {
        return Ok(());
    }
    let words: Vec<(&String, String)> = words.iter().map(|word| (word, plain(word))).filter(|(_, plain)| plain.len() > 1).collect();
    for text in texts.into_iter().map(plain) {
        if let Some((word, _)) = words.iter().find(|(_, plain)| text.contains(plain.as_str())) {
            return Err(Error(Failure { word: Some((*word).clone()), ..Code::BlockedWord.into() }));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_words_however_they_are_written() {
        let words = ["Cat".into(), "bad  nap".into(), "straße".into(), "!!".into()];
        let found = |text| check(&words, [text]).err().and_then(|error| error.0.word);
        for (text, word) in [("a cat.", "Cat"), ("CÁT!", "Cat"), ("**cat**", "Cat"), ("such a bad-nap", "bad  nap"), ("in der Straße", "straße"), ("ｃａｔ", "Cat")] {
            assert_eq!(found(text).as_deref(), Some(word), "{text}");
        }
        for text in ["concatenate", "cats", "bad naps", "nap bad", "!!", "", "🐱"] {
            assert_eq!(found(text), None, "{text}");
        }
        assert!(is_one("ok") && !is_one(" ?! "));
    }
}
