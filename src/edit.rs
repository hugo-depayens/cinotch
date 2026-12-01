//! Поле ввода: текст по буквам, курсор, выделение (Shift+стрелки, Ctrl+A), слова (Ctrl+стрелки),
//! вырезать/копировать/вставить. Общее для вопроса к Claude, задач и адресов «Пульса».

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineEdit {
    pub chars: Vec<char>,
    pub caret: usize,
    /// Второй конец выделения (None — выделения нет).
    pub anchor: Option<usize>,
    /// Можно ли переносить строку (Shift+Enter).
    pub multiline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Left,
    Right,
    Home,
    End,
    Up,
    Down,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl LineEdit {
    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn clear(&mut self) {
        self.chars.clear();
        self.caret = 0;
        self.anchor = None;
    }

    pub fn set(&mut self, s: &str) {
        self.chars = s.chars().collect();
        self.caret = self.chars.len();
        self.anchor = None;
    }

    /// Выделение по порядку (начало, конец), если не пустое.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        let (x, y) = (a.min(self.caret), a.max(self.caret));
        (x < y).then_some((x, y))
    }

    pub fn selected(&self) -> Option<String> {
        self.selection().map(|(a, b)| self.chars[a..b].iter().collect())
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.chars.len();
    }

    /// Убрать выделенное; true — что-то было выделено.
    fn cut_selection(&mut self) -> bool {
        match self.selection() {
            Some((a, b)) => {
                self.chars.drain(a..b);
                self.caret = a;
                self.anchor = None;
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    pub fn insert(&mut self, s: &str) {
        self.cut_selection();
        let clean: Vec<char> = s
            .chars()
            .filter(|c| *c != '\r')
            .map(|c| if c == '\t' || (c == '\n' && !self.multiline) { ' ' } else { c })
            .filter(|c| !c.is_control() || *c == '\n')
            .collect();
        let at = self.caret.min(self.chars.len());
        let n = clean.len();
        self.chars.splice(at..at, clean);
        self.caret = at + n;
    }

    pub fn cut(&mut self) -> Option<String> {
        let s = self.selected();
        self.cut_selection();
        s
    }

    pub fn backspace(&mut self, word: bool) {
        if self.cut_selection() || self.caret == 0 {
            return;
        }
        let end = self.caret.min(self.chars.len());
        let start = if word { self.word_left(end) } else { end - 1 };
        self.chars.drain(start..end);
        self.caret = start;
    }

    pub fn delete(&mut self, word: bool) {
        if self.cut_selection() || self.caret >= self.chars.len() {
            return;
        }
        let end = if word { self.word_right(self.caret) } else { self.caret + 1 };
        self.chars.drain(self.caret..end);
    }

    fn word_left(&self, mut i: usize) -> usize {
        while i > 0 && !is_word(self.chars[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word(self.chars[i - 1]) {
            i -= 1;
        }
        i
    }

    fn word_right(&self, mut i: usize) -> usize {
        let n = self.chars.len();
        while i < n && !is_word(self.chars[i]) {
            i += 1;
        }
        while i < n && is_word(self.chars[i]) {
            i += 1;
        }
        i
    }

    fn line_start(&self, i: usize) -> usize {
        self.chars[..i].iter().rposition(|c| *c == '\n').map(|p| p + 1).unwrap_or(0)
    }

    fn line_end(&self, i: usize) -> usize {
        self.chars[i..].iter().position(|c| *c == '\n').map(|p| i + p).unwrap_or(self.chars.len())
    }

    /// Сдвинуть курсор; с Shift — расширить выделение, с Ctrl — по словам.
    pub fn go(&mut self, m: Move, shift: bool, ctrl: bool) {
        let n = self.chars.len();
        let c = self.caret.min(n);
        if !shift {
            // Без Shift стрелка схлопывает выделение к своему краю.
            if let Some((a, b)) = self.selection() {
                if matches!(m, Move::Left | Move::Right) && !ctrl {
                    self.caret = if m == Move::Left { a } else { b };
                    self.anchor = None;
                    return;
                }
            }
            self.anchor = None;
        } else if self.anchor.is_none() {
            self.anchor = Some(c);
        }
        self.caret = match m {
            Move::Left if ctrl => self.word_left(c),
            Move::Right if ctrl => self.word_right(c),
            Move::Left => c.saturating_sub(1),
            Move::Right => (c + 1).min(n),
            Move::Home if ctrl => 0,
            Move::End if ctrl => n,
            Move::Home => self.line_start(c),
            Move::End => self.line_end(c),
            Move::Up => {
                let s = self.line_start(c);
                if s == 0 {
                    0
                } else {
                    let ps = self.line_start(s - 1);
                    (ps + (c - s)).min(s - 1)
                }
            }
            Move::Down => {
                let e = self.line_end(c);
                if e >= n {
                    n
                } else {
                    let col = c - self.line_start(c);
                    (e + 1 + col).min(self.line_end(e + 1))
                }
            }
        };
    }

    /// Курсор в позицию (щелчок мышью); с Shift — выделить до неё.
    pub fn place(&mut self, i: usize, shift: bool) {
        if shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.caret);
            }
        } else {
            self.anchor = None;
        }
        self.caret = i.min(self.chars.len());
    }

    /// Двойной щелчок — выделить слово.
    pub fn select_word(&mut self, i: usize) {
        let i = i.min(self.chars.len());
        let a = self.word_left(if i < self.chars.len() && is_word(self.chars[i]) { i + 1 } else { i });
        let b = self.word_right(a);
        self.anchor = Some(a);
        self.caret = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing() {
        let mut e = LineEdit::default();
        e.insert("привет мир");
        e.go(Move::Left, false, true);
        assert_eq!(e.caret, 7);
        e.go(Move::End, true, false);
        assert_eq!(e.selected().as_deref(), Some("мир"));
        e.insert("всем");
        assert_eq!(e.text(), "привет всем");
        e.select_all();
        assert_eq!(e.cut().as_deref(), Some("привет всем"));
        assert!(e.is_empty());
        e.insert("a b\tc\nd");
        assert_eq!(e.text(), "a b c d");
        e.backspace(true);
        assert_eq!(e.text(), "a b c ");
        e.go(Move::Home, false, false);
        e.delete(true);
        assert_eq!(e.text(), " b c ");
    }

    #[test]
    fn lines() {
        let mut e = LineEdit { multiline: true, ..Default::default() };
        e.insert("abc\nde");
        e.go(Move::Up, false, false);
        assert_eq!(e.caret, 2);
        e.go(Move::Down, false, false);
        assert_eq!(e.caret, 6);
        e.select_word(1);
        assert_eq!(e.selected().as_deref(), Some("abc"));
    }
}
