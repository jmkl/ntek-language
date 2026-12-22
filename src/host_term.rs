//! Opt-in terminal UI host functions (behind the `terminal` Cargo
//! feature; the interpreter core itself stays dependency-free).
//!
//! Raw mode + alternate screen + key polling with timeout — enough
//! for select menus and text-mode games (see `examples/menu.ntek`
//! and `examples/doom_tui.ntek`). Hosts that don't enable the feature
//! simply never register these; scripts checked against a host
//! without them get the usual unknown-function error.
//!
//! Lifecycle: `term_enter()` switches to raw mode on the alternate
//! screen with the cursor hidden; `term_leave()` restores everything.
//! Scripts must call `term_leave()` on every exit path (quit key,
//! game over) — if the process dies mid-TUI the terminal may be left
//! raw/in alternate screen (the user remedy is `reset`).

use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::style::{
    Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor,
};
use crossterm::terminal::{
    self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate,
    EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, queue};

use crate::engine::Engine;

fn map_key(code: KeyCode, modifiers: KeyModifiers) -> String {
    match code {
        KeyCode::Char('c') | KeyCode::Char('C') if modifiers.contains(KeyModifiers::CONTROL) => {
            "ctrl-c".to_string()
        }
        KeyCode::Char(c) => c.to_lowercase().to_string(),
        KeyCode::Up => "up".to_string(),
        KeyCode::Down => "down".to_string(),
        KeyCode::Left => "left".to_string(),
        KeyCode::Right => "right".to_string(),
        KeyCode::Enter => "enter".to_string(),
        KeyCode::Esc => "esc".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Tab => "tab".to_string(),
        KeyCode::BackTab => "back-tab".to_string(),
        KeyCode::Delete => "delete".to_string(),
        KeyCode::Home => "home".to_string(),
        KeyCode::End => "end".to_string(),
        KeyCode::PageUp => "page-up".to_string(),
        KeyCode::PageDown => "page-down".to_string(),
        other => format!("{other:?}").to_lowercase(),
    }
}

/// Wait up to `timeout_ms` for a keypress. `None` on timeout (and
/// whenever there is no usable terminal input, e.g. piped stdin).
fn key_in_impl(timeout_ms: i64) -> Option<String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match event::poll(remaining) {
            Ok(true) => match event::read() {
                Ok(Event::Key(key)) => {
                    if key.kind != KeyEventKind::Release {
                        return Some(map_key(key.code, key.modifiers));
                    }
                }
                Ok(_) => {} // resize/mouse/etc: keep waiting
                Err(_) => return None,
            },
            Ok(false) => return None,
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
    }
}

enum MenuChoice {
    Cancelled,
    One(String),
    Many(Vec<String>),
}

/// Draw one menu frame with color. The whole frame is queued into one
/// buffer and written with a single flush inside a synchronized update
/// (where the terminal supports it), and no full-screen clear is used:
/// each line is cleared as it is rewritten. That is what keeps the menu
/// from flickering while the selection moves.
fn draw_menu(
    out: &mut std::io::Stdout,
    title: &str,
    items: &[String],
    multi: bool,
    sel: usize,
    checked: &[bool],
) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut buf: Vec<u8> = Vec::new();
    let _ = queue!(buf, BeginSynchronizedUpdate);
    if !title.is_empty() {
        let _ = queue!(
            buf,
            MoveTo(2, 1),
            Clear(ClearType::UntilNewLine),
            SetAttribute(Attribute::Bold),
            SetForegroundColor(Color::Cyan),
            Print(title),
            ResetColor
        );
    }
    for (i, item) in items.iter().enumerate() {
        let row = (3 + i) as u16;
        let _ = queue!(buf, MoveTo(2, row), Clear(ClearType::UntilNewLine));
        if i == sel {
            let _ = queue!(
                buf,
                SetAttribute(Attribute::Bold),
                SetForegroundColor(Color::Yellow),
                Print("›"),
            );
        } else {
            let _ = queue!(buf, Print(" "));
        }
        if multi {
            if checked[i] {
                let _ = queue!(buf, SetForegroundColor(Color::Green), Print(" [x]"));
            } else {
                let _ = queue!(buf, SetForegroundColor(Color::DarkGrey), Print(" [ ]"));
            }
        }
        let _ = queue!(
            buf,
            SetForegroundColor(if i == sel { Color::White } else { Color::Grey }),
            Print(format!(" {item}")),
            ResetColor
        );
    }
    let hint_row = (4 + items.len()) as u16;
    let hint = if multi {
        "up/down + space toggle, enter confirm, q quits"
    } else {
        "up/down + enter, q quits"
    };
    let _ = queue!(
        buf,
        MoveTo(2, hint_row),
        Clear(ClearType::UntilNewLine),
        SetForegroundColor(Color::DarkGrey),
        Print(hint),
        ResetColor,
        EndSynchronizedUpdate
    );
    out.write_all(&buf)?;
    out.flush()
}

/// Shared select-menu loop behind `menu` (single) and `menu_multi`.
/// Enters/leaves the alternate screen itself; arrows/j/k move,
/// Enter confirms, space toggles (multi only), q/esc/ctrl-c cancels.
fn run_menu(title: &str, items: &[String], multi: bool) -> MenuChoice {
    if items.is_empty() {
        return MenuChoice::Cancelled;
    }
    if terminal::enable_raw_mode().is_err() {
        return MenuChoice::Cancelled;
    }
    let mut out = std::io::stdout();
    if execute!(out, EnterAlternateScreen, Hide).is_err() {
        let _ = terminal::disable_raw_mode();
        return MenuChoice::Cancelled;
    }
    let mut sel: usize = 0;
    let mut checked: Vec<bool> = vec![false; items.len()];
    let mut choice = MenuChoice::Cancelled;
    'outer: loop {
        if draw_menu(&mut out, title, items, multi, sel, &checked).is_err() {
            break;
        }

        match event::read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                match map_key(key.code, key.modifiers).as_str() {
                    "up" | "k" => sel = (sel + items.len() - 1) % items.len(),
                    "down" | "j" => sel = (sel + 1) % items.len(),
                    " " if multi => checked[sel] = !checked[sel],
                    "enter" => {
                        choice = if multi {
                            MenuChoice::Many(
                                items
                                    .iter()
                                    .zip(&checked)
                                    .filter(|(_, on)| **on)
                                    .map(|(item, _)| item.clone())
                                    .collect(),
                            )
                        } else {
                            MenuChoice::One(items[sel].clone())
                        };
                        break 'outer;
                    }
                    "q" | "esc" | "ctrl-c" => break 'outer,
                    _ => {}
                }
            }
            Ok(_) => {}
            Err(_) => break 'outer,
        }
    }
    let _ = execute!(out, Show, LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
    choice
}

/// Register the terminal UI functions on `engine` (see module docs).
pub fn register_terminal_fns(engine: &mut Engine) -> &mut Engine {
    engine.register_fn("term_enter", || -> Result<(), String> {
        terminal::enable_raw_mode().map_err(|e| e.to_string())?;
        let mut out = std::io::stdout();
        execute!(out, EnterAlternateScreen, Hide).map_err(|e| e.to_string())
    });
    engine.register_fn("term_leave", || -> Result<(), String> {
        let mut out = std::io::stdout();
        let shown = execute!(out, Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
        shown.map_err(|e| e.to_string())
    });
    engine.register_fn("term_clear", || -> Result<(), String> {
        let mut out = std::io::stdout();
        execute!(out, Clear(ClearType::All), MoveTo(0, 0)).map_err(|e| e.to_string())
    });
    engine.register_fn("term_at", |x: i64, y: i64, text: String| -> Result<(), String> {
        let col = u16::try_from(x.max(0)).unwrap_or(u16::MAX);
        let row = u16::try_from(y.max(0)).unwrap_or(u16::MAX);
        let mut out = std::io::stdout();
        queue!(out, MoveTo(col, row), Print(text))
            .map_err(|e| e.to_string())?;
        use std::io::Write as _;
        out.flush().map_err(|e| e.to_string())
    });
    engine.register_fn("term_size", || -> Result<Vec<i64>, String> {
        let (cols, rows) = terminal::size().map_err(|e| e.to_string())?;
        Ok(vec![cols as i64, rows as i64])
    });
    engine.register_fn("key_in", |ms: i64| -> Option<String> { key_in_impl(ms) });
    engine.register_fn("menu", |title: String, items: Vec<String>| -> Option<String> {
        match run_menu(&title, &items, false) {
            MenuChoice::One(item) => Some(item),
            _ => None,
        }
    });
    engine.register_fn(
        "menu_multi",
        |title: String, items: Vec<String>| -> Option<Vec<String>> {
            match run_menu(&title, &items, true) {
                MenuChoice::Many(picked) => Some(picked),
                _ => None,
            }
        },
    );
    for (name, doc) in [
        ("term_enter", "Enter raw mode and the alternate screen."),
        ("term_leave", "Leave raw mode and the alternate screen."),
        ("term_clear", "Clear the screen and move to (0, 0)."),
        ("term_at", "Move to (x, y) and print text there."),
        ("term_size", "The terminal size as [columns, rows]."),
        ("key_in", "Wait up to ms for a key press (none on timeout)."),
        ("menu", "Show a menu and return the picked item (none when cancelled)."),
        ("menu_multi", "Show a multi-select menu and return the picked items."),
    ] {
        engine.set_host_doc(name, doc);
    }
    engine
}
