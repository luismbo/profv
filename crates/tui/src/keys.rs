//! Names of keys, as in Emacs.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub fn name(event: KeyEvent) -> Option<String> {
    let mut name = match event.code {
        // Shift is already in the character.
        KeyCode::Char(' ') => "SPC".to_owned(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "RET".to_owned(),
        KeyCode::Tab if event.modifiers.contains(KeyModifiers::SHIFT) => "S-TAB".to_owned(),
        KeyCode::Tab => "TAB".to_owned(),
        KeyCode::BackTab => "S-TAB".to_owned(),
        KeyCode::Backspace | KeyCode::Delete => "DEL".to_owned(),
        KeyCode::Esc => "ESC".to_owned(),
        KeyCode::Left => "<left>".to_owned(),
        KeyCode::Right => "<right>".to_owned(),
        KeyCode::Up => "<up>".to_owned(),
        KeyCode::Down => "<down>".to_owned(),
        KeyCode::Home => "<home>".to_owned(),
        KeyCode::End => "<end>".to_owned(),
        KeyCode::PageUp => "<prior>".to_owned(),
        KeyCode::PageDown => "<next>".to_owned(),
        _ => return None,
    };
    let arrow = matches!(event.code, KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down);
    if arrow && event.modifiers.contains(KeyModifiers::SHIFT) {
        name.insert_str(0, "S-");
    }
    if event.modifiers.contains(KeyModifiers::ALT) {
        name.insert_str(0, "M-");
    }
    if event.modifiers.contains(KeyModifiers::CONTROL) {
        name.insert_str(0, "C-");
    }
    Some(name)
}

/// The character that `key` types, if any.
pub fn typed(key: &str) -> Option<char> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        _ if key == "SPC" => Some(' '),
        (Some(c), None) if !c.is_control() => Some(c),
        _ => None,
    }
}
