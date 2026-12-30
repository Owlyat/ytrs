//! Single-line text input backed by `ratatui-textarea`.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::*;
use ratatui::widgets::Paragraph;
use ratatui_textarea::{CursorMove, TextArea};

#[derive(Clone)]
pub struct TextInput(TextArea<'static>);

impl Default for TextInput {
    fn default() -> Self {
        let mut area = TextArea::default();
        // The default underlines the whole line.
        area.set_cursor_line_style(Style::default());
        Self(area)
    }
}

impl TextInput {
    pub fn text(&self) -> &str {
        self.0.lines().first().map_or("", String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.text().is_empty()
    }

    /// Replace the content and put the cursor at the end.
    pub fn set(&mut self, text: impl Into<String>) {
        let mut area = Self::default().0;
        area.insert_str(text.into().replace(['\r', '\n'], " "));
        area.move_cursor(CursorMove::End);
        self.0 = area;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Apply an editing key (typing, cursor movement, deletion, undo…).
    /// Keys that would add a line are ignored; `Ctrl+Backspace` clears.
    pub fn handle(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab | KeyCode::Esc => {}
            KeyCode::Char('m') if ctrl => {}
            KeyCode::Backspace if ctrl => self.clear(),
            _ => {
                self.0.input(key);
            }
        }
    }

    /// Draw the text; the cursor only shows while `focused`.
    pub fn render(&self, area: Rect, buf: &mut Buffer, focused: bool, style: Style) {
        if focused {
            let mut editor = self.0.clone();
            editor.set_style(style);
            editor.set_cursor_line_style(style);
            editor.set_cursor_style(style.add_modifier(Modifier::REVERSED));
            (&editor).render(area, buf);
        } else {
            Paragraph::new(self.text()).style(style).render(area, buf);
        }
    }
}
