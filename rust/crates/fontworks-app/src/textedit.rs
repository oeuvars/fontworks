//! A small text editor for form fields and the feature code: a caret,
//! typing, delete, arrows, home/end and paste. GPUI 0.2.2 has no text field,
//! and the form and code view need nothing more than this.

use gpui::Keystroke;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Changed,
    Moved,
    Commit,
    Cancel,
    Ignored,
}

#[derive(Clone, Debug)]
pub struct TextEdit {
    pub text: String,
    /// Caret as a byte offset on a char boundary.
    pub caret: usize,
    pub multiline: bool,
}

impl TextEdit {
    pub fn new(text: String, multiline: bool) -> Self {
        let caret = text.len();
        TextEdit { text, caret, multiline }
    }

    pub fn insert(&mut self, s: &str) {
        let s = if self.multiline { s.to_string() } else { s.replace(['\n', '\r'], " ") };
        self.text.insert_str(self.caret, &s);
        self.caret += s.len();
    }

    fn prev_boundary(&self, i: usize) -> usize {
        self.text[..i].char_indices().last().map_or(0, |(j, _)| j)
    }

    fn next_boundary(&self, i: usize) -> usize {
        self.text[i..].chars().next().map_or(i, |c| i + c.len_utf8())
    }

    /// Caret as (line, column in chars).
    pub fn line_col(&self) -> (usize, usize) {
        let before = &self.text[..self.caret];
        let line = before.matches('\n').count();
        let col = before.rsplit('\n').next().unwrap_or("").chars().count();
        (line, col)
    }

    fn line_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |j| j + 1)
    }

    fn line_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |j| i + j)
    }

    /// Moves to the same column on the line above (`-1`) or below (`1`).
    fn vertical(&mut self, dir: i32) {
        let col = self.text[self.line_start(self.caret)..self.caret].chars().count();
        let target_start = if dir < 0 {
            let start = self.line_start(self.caret);
            if start == 0 {
                return;
            }
            self.line_start(start - 1)
        } else {
            let end = self.line_end(self.caret);
            if end == self.text.len() {
                return;
            }
            end + 1
        };
        let end = self.line_end(target_start);
        self.caret = self.text[target_start..end].char_indices().nth(col).map_or(end, |(j, _)| target_start + j);
    }

    pub fn key(&mut self, k: &Keystroke) -> Outcome {
        let m = k.modifiers;
        match k.key.as_str() {
            "escape" => return Outcome::Cancel,
            "enter" if !self.multiline || m.platform => return Outcome::Commit,
            "enter" => {
                // Keep the current line's indentation.
                let start = self.line_start(self.caret);
                let indent: String = self.text[start..].chars().take_while(|c| *c == ' ').collect();
                self.insert(&format!("\n{indent}"));
                return Outcome::Changed;
            }
            "tab" if self.multiline => {
                self.insert("    ");
                return Outcome::Changed;
            }
            "backspace" => {
                if self.caret == 0 {
                    return Outcome::Ignored;
                }
                let p = self.prev_boundary(self.caret);
                self.text.replace_range(p..self.caret, "");
                self.caret = p;
                return Outcome::Changed;
            }
            "delete" => {
                let n = self.next_boundary(self.caret);
                if n == self.caret {
                    return Outcome::Ignored;
                }
                self.text.replace_range(self.caret..n, "");
                return Outcome::Changed;
            }
            "left" => self.caret = if m.platform { self.line_start(self.caret) } else { self.prev_boundary(self.caret) },
            "right" => self.caret = if m.platform { self.line_end(self.caret) } else { self.next_boundary(self.caret) },
            "home" => self.caret = self.line_start(self.caret),
            "end" => self.caret = self.line_end(self.caret),
            "up" if self.multiline => self.vertical(-1),
            "down" if self.multiline => self.vertical(1),
            _ => {
                if m.platform || m.control {
                    return Outcome::Ignored;
                }
                match &k.key_char {
                    Some(s) if !s.is_empty() && !s.chars().any(char::is_control) => {
                        self.insert(s);
                        return Outcome::Changed;
                    }
                    _ => return Outcome::Ignored,
                }
            }
        }
        Outcome::Moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> Keystroke {
        Keystroke::parse(k).unwrap()
    }

    #[test]
    fn edits_lines_and_keeps_indentation() {
        let mut t = TextEdit::new("feature liga {".into(), true);
        assert_eq!(t.key(&key("enter")), Outcome::Changed);
        t.insert("    sub f i by fi;");
        t.key(&key("enter"));
        assert!(t.text.ends_with("fi;\n    "));
        t.key(&key("up"));
        assert_eq!(t.line_col().0, 1);
        t.key(&key("backspace"));
        assert_eq!(t.key(&key("cmd-enter")), Outcome::Commit);

        let mut f = TextEdit::new("Regular".into(), false);
        f.key(&key("backspace"));
        // A pasted line break becomes a space in a one-line field.
        f.insert("r\nX");
        assert_eq!(f.text, "Regular X");
        assert_eq!(f.key(&key("enter")), Outcome::Commit);
    }
}
