// Intercept pastes: show a long paste as a compact placeholder while
// composing, and expand it back to the full text on submit.
// cargo run --example paste_interceptor --features system_clipboard
//
// Without an interceptor, reedline inserts a paste verbatim, which floods the
// composer when the clipboard holds a whole file. A `PasteInterceptor` hands
// that decision to the host: `on_terminal_paste` gets the text of a bracketed
// paste, `on_system_paste` reads the clipboard itself for `EditCommand::PasteSystem`,
// both return what (if anything) reedline should insert, and
// `expand_on_submit` may replace the buffer when the line is submitted.
//
// The example turns bracketed paste on, so the terminal's own paste shortcut
// arrives as one paste and goes through `on_terminal_paste`. By default
// `PasteSystem` is only bound to Ctrl+Shift+V, which is also the paste shortcut
// of most terminals, so the terminal takes it before reedline sees it. The
// example binds `PasteSystem` to Ctrl+V as well, which the terminal leaves
// alone. A terminal without bracketed paste injects the clipboard as ordinary
// key events instead, which is a different problem: see the `paste_burst`
// example.
//
// How to try it:
//   1. Copy three or more lines of text to the system clipboard.
//   2. Paste with the terminal's shortcut, or press Ctrl+V. The line shows
//      `[Pasted text #1 +5 lines]` instead of the five pasted lines; the real
//      text is stashed in the host.
//   3. Type some text around the placeholder, then press Enter. The submitted
//      line, and the buffer handed back in `Signal::Success`, contain the full
//      pasted text with the placeholder replaced.
//   4. Paste something shorter than three lines: it is inserted verbatim,
//      because there is nothing worth hiding.
//
// Abort with Ctrl-C or Ctrl-D.

use reedline::{
    default_emacs_keybindings, DefaultPrompt, EditCommand, Emacs, KeyCode, KeyModifiers,
    Keybindings, PasteAction, PasteInterceptor, Reedline, ReedlineEvent, Signal,
};
use std::io;
use std::sync::{Arc, Mutex};

/// Pastes at least this many lines long are replaced by a placeholder.
const PLACEHOLDER_MIN_LINES: usize = 3;

/// Bind `PasteSystem` to a key the terminal leaves alone, so the interceptor is
/// actually reachable. Only a lone `PasteSystem` is intercepted, so bind it on
/// its own rather than inside a larger batch of edit commands.
fn add_paste_keybinding(keybindings: &mut Keybindings) {
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('v'),
        ReedlineEvent::Edit(vec![EditCommand::PasteSystem]),
    );
}

/// Keeps the full text of every paste that was replaced by a placeholder,
/// paired with the placeholder that stands in for it.
#[derive(Default)]
struct PlaceholderInterceptor {
    stash: Mutex<Vec<(String, String)>>,
}

impl PlaceholderInterceptor {
    /// Stash a long paste and hand back its placeholder; a short one goes in
    /// as it is, since there is nothing worth hiding.
    fn collapse(&self, text: String) -> PasteAction {
        let lines = text.lines().count();
        if lines < PLACEHOLDER_MIN_LINES {
            return PasteAction::InsertText(text);
        }

        let mut stash = self.stash.lock().expect("paste stash poisoned");
        let placeholder = format!("[Pasted text #{} +{} lines]", stash.len() + 1, lines);
        stash.push((placeholder.clone(), text));
        PasteAction::InsertText(placeholder)
    }
}

impl PasteInterceptor for PlaceholderInterceptor {
    fn on_system_paste(&self) -> Option<PasteAction> {
        // Returning `Some` takes the clipboard read over from reedline.
        // Reading it here is what lets a host inspect the raw payload before
        // deciding what the line buffer should show.
        let text = match arboard::Clipboard::new().and_then(|mut cb| cb.get_text()) {
            Ok(text) if !text.is_empty() => text,
            // Empty clipboard or a read error: insert nothing.
            _ => return Some(PasteAction::Noop),
        };
        Some(self.collapse(text))
    }

    fn on_terminal_paste(&self, text: &str) -> PasteAction {
        // The terminal's own paste shortcut, with bracketed paste on.
        self.collapse(text.to_owned())
    }

    fn expand_on_submit(&self, buffer: &str) -> Option<String> {
        // Called on submit, before the final repaint: the expanded text is
        // what reedline paints, returns in `Signal::Success`, and records in
        // history. Read-only by contract: entries stay in the stash, so a
        // placeholder still expands if the line is composed again.
        let stash = self.stash.lock().expect("paste stash poisoned");
        let mut expanded = buffer.to_string();
        for (placeholder, text) in stash.iter() {
            expanded = expanded.replace(placeholder, text);
        }
        if expanded == buffer {
            None
        } else {
            Some(expanded)
        }
    }
}

fn main() -> io::Result<()> {
    println!("Copy a few lines of text, then paste them or press Ctrl+V at the prompt.");
    println!("Pastes of {PLACEHOLDER_MIN_LINES} lines or more are shown as a placeholder while");
    println!("you compose, and expand to the full text when you press Enter.");
    println!("Abort with Ctrl-C or Ctrl-D.");

    let mut keybindings = default_emacs_keybindings();
    add_paste_keybinding(&mut keybindings);

    let interceptor = Arc::new(PlaceholderInterceptor::default());
    let mut line_editor = Reedline::create()
        .with_edit_mode(Box::new(Emacs::new(keybindings)))
        .use_bracketed_paste(true)
        .with_paste_interceptor(interceptor);
    let prompt = DefaultPrompt::default();

    loop {
        match line_editor.read_line(&prompt)? {
            Signal::Success(buffer) => {
                println!("We processed: {buffer}");
            }
            Signal::CtrlD | Signal::CtrlC => {
                println!("\nAborted!");
                break Ok(());
            }
            _ => {}
        }
    }
}
