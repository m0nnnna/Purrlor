//! A box that one types in.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Default, Clone)]
pub struct Typing {
    text: String,
    /// Where the next letter goes, in bytes.
    at: usize,
}

impl Typing {
    pub fn with(text: impl Into<String>) -> Self {
        let text = text.into();
        Self { at: text.len(), text }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn take(&mut self) -> String {
        self.at = 0;
        std::mem::take(&mut self.text)
    }

    pub fn put(&mut self, more: &str) {
        // Only line breaks of what a terminal sends are text.
        let more: String = more.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|letter| *letter == '\n' || !letter.is_control()).collect();
        self.text.insert_str(self.at, &more);
        self.at += more.len();
    }

    fn before(&self) -> usize {
        self.text[..self.at].grapheme_indices(true).next_back().map_or(0, |(at, _)| at)
    }

    fn after(&self) -> usize {
        self.at + self.text[self.at..].graphemes(true).next().map_or(0, str::len)
    }

    /// Where the word before ends and begins.
    fn word(&self) -> usize {
        self.text[..self.at].trim_end().rfind(char::is_whitespace).map_or(0, |space| space + self.text[space..].chars().next().map_or(1, char::len_utf8))
    }

    /// True if the key was for it.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('w') if control => {
                let from = self.word();
                self.text.replace_range(from..self.at, "");
                self.at = from;
            }
            KeyCode::Char('u') if control => {
                self.text.replace_range(..self.at, "");
                self.at = 0;
            }
            KeyCode::Char('a') if control => self.at = 0,
            KeyCode::Char('e') if control => self.at = self.text.len(),
            // AltGr comes as both in some terminals.
            KeyCode::Char(letter) if !control && !key.modifiers.contains(KeyModifiers::ALT) || (control && key.modifiers.contains(KeyModifiers::ALT)) => self.put(letter.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace => {
                let from = self.before();
                self.text.replace_range(from..self.at, "");
                self.at = from;
            }
            KeyCode::Delete => {
                let to = self.after();
                self.text.replace_range(self.at..to, "");
            }
            KeyCode::Left => self.at = self.before(),
            KeyCode::Right => self.at = self.after(),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = self.text.len(),
            _ => return false,
        }
        true
    }

    /// The text in lines of this width, and the column and line of the cursor.
    pub fn lines(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let width = width.max(2);
        let (mut lines, mut column, mut cursor) = (vec![String::new()], 0, (0, 0));
        for (at, letter) in self.text.grapheme_indices(true) {
            let wide = letter.width();
            if letter != "\n" && column + wide > width {
                lines.push(String::new());
                column = 0;
            }
            if at == self.at {
                cursor = (column, lines.len() - 1);
            }
            if letter == "\n" {
                lines.push(String::new());
                column = 0;
            } else if let Some(line) = lines.last_mut() {
                line.push_str(letter);
                column += wide;
            }
        }
        if self.at == self.text.len() {
            // It needs room of its own behind a full line.
            if column >= width {
                lines.push(String::new());
                column = 0;
            }
            cursor = (column, lines.len() - 1);
        }
        (lines, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(typing: &mut Typing, keys: &[(KeyCode, KeyModifiers)]) {
        for (code, with) in keys {
            assert!(typing.key(KeyEvent::new(*code, *with)));
        }
    }

    #[test]
    fn whole_letters_go() {
        const NONE: KeyModifiers = KeyModifiers::NONE;
        let mut typing = Typing::with("né👩‍🚀x");
        press(&mut typing, &[(KeyCode::Left, NONE), (KeyCode::Backspace, NONE)]);
        assert_eq!(typing.text(), "néx");
        press(&mut typing, &[(KeyCode::Home, NONE), (KeyCode::Delete, NONE), (KeyCode::Char('m'), NONE)]);
        assert_eq!(typing.text(), "méx");
        let mut typing = Typing::with("one two\u{a0}three ");
        press(&mut typing, &[(KeyCode::Char('w'), KeyModifiers::CONTROL)]);
        assert_eq!(typing.text(), "one two\u{a0}");
        press(&mut typing, &[(KeyCode::Char('u'), KeyModifiers::CONTROL)]);
        assert!(typing.is_empty());
    }

    #[test]
    fn long_text_goes_on_below() {
        let mut typing = Typing::with("abcd猫\ne");
        assert_eq!(typing.lines(5), (vec!["abcd".into(), "猫".into(), "e".into()], (1, 2)));
        typing.key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(typing.lines(5).1, (0, 0));
        assert_eq!(Typing::with("abcde").lines(5), (vec!["abcde".into(), String::new()], (0, 1)));
        assert_eq!(Typing::default().lines(5), (vec![String::new()], (0, 0)));
    }

    #[test]
    fn pasting_brings_text_only() {
        let mut typing = Typing::default();
        typing.put("a\r\nb\u{1b}[31m\rc");
        assert_eq!(typing.text(), "a\nb[31m\nc");
    }
}
