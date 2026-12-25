//! Однострочное поле ввода с курсором в символах и переносом отображения.
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    pub text: String,
    /// Позиция курсора в символах (`0..=char_count`).
    pub cursor: usize,
}

impl TextInput {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        Self { text, cursor }
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn insert_char(&mut self, ch: char) {
        if ch == '\n' || ch == '\r' {
            return;
        }
        let byte_pos = self.byte_index(self.cursor);
        self.text.insert(byte_pos, ch);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = self.byte_index(self.cursor - 1);
        let end = self.byte_index(self.cursor);
        self.text.replace_range(start..end, "");
        self.cursor -= 1;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.char_len() {
            return;
        }
        let start = self.byte_index(self.cursor);
        let end = self.byte_index(self.cursor + 1);
        self.text.replace_range(start..end, "");
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        if self.cursor < self.char_len() {
            self.cursor += 1;
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.char_len();
    }

    pub fn set_text(&mut self, value: &str) {
        self.text = value.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        self.cursor = self.char_len();
    }

    /// Байтовый индекс символа `char_pos` (с защитой от выхода за пределы).
    pub fn byte_index(&self, char_pos: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_pos)
            .map(|(idx, _)| idx)
            .unwrap_or(self.text.len())
    }

    /// Координаты курсора `(строка, колонка в ячейках)` при мягком переносе по `width`.
    pub fn cursor_screen_pos(&self, width: usize) -> (usize, usize) {
        let width = width.max(1);
        let before: String = self.text.chars().take(self.cursor).collect();
        let wrapped = wrap_text(&self.text, width);
        let cursor_lines = wrap_text(&before, width);
        // Если курсор ровно на границе строки и это конец текста — курсор на следующей строке.
        if before.is_empty() {
            return (0, 0);
        }
        let last = cursor_lines.last().cloned().unwrap_or_default();
        let line_idx = cursor_lines.len().saturating_sub(1);
        if line_idx + 1 == wrapped.len() && last.chars().count() > 0 {
            let last_width: usize = last
                .chars()
                .map(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0))
                .sum();
            if last_width >= width {
                return (line_idx + 1, 0);
            }
        }
        let col: usize = last
            .chars()
            .map(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0))
            .sum();
        (line_idx, col.min(width - 1))
    }
}

/// Словесный перенос строки по ширине в терминальных ячейках.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_w = 0usize;
        for word in raw_line.split(' ') {
            let word_w: usize = UnicodeWidthStr::width(word);
            let extra = if current.is_empty() { 0 } else { 1 };
            if current_w + extra + word_w <= width {
                if extra > 0 {
                    current.push(' ');
                    current_w += 1;
                }
                current.push_str(word);
                current_w += word_w;
                continue;
            }
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
                current_w = 0;
            }
            // Очень длинное слово разбиваем по ячейкам.
            if word_w > width {
                let mut chunk = String::new();
                let mut chunk_w = 0usize;
                for ch in word.chars() {
                    let ch_w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                    if chunk_w + ch_w > width && !chunk.is_empty() {
                        out.push(std::mem::take(&mut chunk));
                        chunk_w = 0;
                    }
                    chunk.push(ch);
                    chunk_w += ch_w;
                }
                if !chunk.is_empty() {
                    current_w = chunk_w;
                    current = chunk;
                }
            } else {
                current.push_str(word);
                current_w = word_w;
            }
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyrillic_editing_keeps_cursor_on_char_boundaries() {
        let mut input = TextInput::default();
        for ch in "Привет".chars() {
            input.insert_char(ch);
        }
        assert_eq!(input.text, "Привет");
        input.move_left();
        input.insert_char('ю');
        assert_eq!(input.text, "Привеют");
        input.backspace();
        assert_eq!(input.text, "Привет");
        input.home();
        input.delete();
        assert_eq!(input.text, "ривет");
    }

    #[test]
    fn wrap_breaks_long_words_and_keeps_paragraphs() {
        let lines = wrap_text("aaaa bbbb\n\ncccccccccc", 5);
        assert_eq!(lines, vec!["aaaa", "bbbb", "", "ccccc", "ccccc"]);
        assert!(wrap_text("привет мир", 6).len() >= 2);
    }
}
