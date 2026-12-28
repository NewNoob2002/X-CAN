//! Display-width-aware string formatting and UTF-8 text input for ASCII and CJK text.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Terminal column width of a string (CJK characters count as 2 columns).
pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Truncate `text` so its terminal display width does not exceed `max_width`.
/// Never splits a multi-byte or double-width character; appends `…` when truncated
/// and room allows.
pub fn truncate_to_width(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_owned();
    }
    let ellipsis = '…';
    let ellipsis_w = UnicodeWidthChar::width(ellipsis).unwrap_or(1);
    if max_width <= ellipsis_w {
        let mut out = String::new();
        let mut used = 0;
        for ch in text.chars() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + w > max_width {
                break;
            }
            out.push(ch);
            used += w;
        }
        return out;
    }
    let budget = max_width - ellipsis_w;
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push(ellipsis);
    out
}

/// Truncate or right-pad `text` with ASCII spaces to exact `target_width` terminal columns.
pub fn pad_right(text: &str, target_width: usize) -> String {
    let mut out = truncate_to_width(text, target_width);
    let w = display_width(&out);
    if w < target_width {
        out.extend(std::iter::repeat_n(' ', target_width - w));
    }
    out
}

/// Single-line UTF-8 text input with character-boundary cursor movement and CJK-aware
/// visual column calculation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    value: String,
    /// Byte offset into `value`, always on a UTF-8 char boundary (`<= value.len()`).
    cursor: usize,
}

impl TextInput {
    pub fn new(initial: impl Into<String>) -> Self {
        let value = initial.into();
        let cursor = value.len();
        Self { value, cursor }
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.value = text.into();
        self.cursor = self.value.len();
    }

    pub fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn insert_char(&mut self, ch: char) {
        self.value.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = prev_char_boundary(&self.value, self.cursor);
        self.value.drain(prev..self.cursor);
        self.cursor = prev;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.value.len() {
            return;
        }
        let next = next_char_boundary(&self.value, self.cursor);
        self.value.drain(self.cursor..next);
    }

    pub fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor = prev_char_boundary(&self.value, self.cursor);
        }
    }

    pub fn move_right(&mut self) {
        if self.cursor < self.value.len() {
            self.cursor = next_char_boundary(&self.value, self.cursor);
        }
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.value.len();
    }

    /// Display column of the cursor from the start of the text.
    pub fn cursor_display_col(&self) -> usize {
        display_width(&self.value[..self.cursor])
    }

    /// Slice of `value` fitting inside `viewport_width` columns with the cursor visible,
    /// returning `(visible_text, cursor_column_within_viewport)`.
    pub fn visible_slice(&self, viewport_width: usize) -> (&str, u16) {
        if viewport_width == 0 {
            return ("", 0);
        }
        let cursor_col = self.cursor_display_col();
        let scroll_target = cursor_col.saturating_sub(viewport_width.saturating_sub(1));

        // Advance start byte until accumulated display width >= scroll_target.
        let mut start_byte = 0;
        let mut skipped_width = 0;
        for (idx, ch) in self.value.char_indices() {
            if skipped_width >= scroll_target || idx >= self.cursor {
                start_byte = idx;
                break;
            }
            skipped_width += UnicodeWidthChar::width(ch).unwrap_or(0);
            start_byte = idx + ch.len_utf8();
        }

        // Take as many complete characters from `start_byte` as fit within `viewport_width`.
        let tail = &self.value[start_byte..];
        let mut end_rel = 0;
        let mut used = 0;
        for (rel_idx, ch) in tail.char_indices() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + w > viewport_width {
                break;
            }
            used += w;
            end_rel = rel_idx + ch.len_utf8();
        }
        let visible = &tail[..end_rel];
        let cursor_rel = display_width(&self.value[start_byte..self.cursor]);
        let clamped = cursor_rel.min(viewport_width.saturating_sub(1));
        (visible, clamped as u16)
    }
}

fn prev_char_boundary(s: &str, mut byte_idx: usize) -> usize {
    byte_idx = byte_idx.min(s.len());
    while byte_idx > 0 {
        byte_idx -= 1;
        if s.is_char_boundary(byte_idx) {
            return byte_idx;
        }
    }
    0
}

fn next_char_boundary(s: &str, mut byte_idx: usize) -> usize {
    byte_idx = byte_idx.min(s.len());
    while byte_idx < s.len() {
        byte_idx += 1;
        if s.is_char_boundary(byte_idx) {
            return byte_idx;
        }
    }
    s.len()
}
