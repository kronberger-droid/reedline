//! A generic paste-interception hook.
//!
//! Reedline inserts a paste verbatim: a bracketed paste the terminal sends as
//! one [`Event::Paste`](crossterm::event::Event::Paste), and, under the
//! `system_clipboard` feature, `EditCommand::PasteSystem` (bound to
//! Ctrl+Shift+V by default), which reads the OS clipboard.
//! Some hosts want to intervene — for example, turn a large or image paste into
//! a compact reference token (`[Pasted text #N +M lines]`) while stashing the
//! real content elsewhere, then expand it back on submit. This keeps a
//! chat-style / REPL composer readable, a common pattern in modern terminal
//! CLIs. This hook lets a host own that decision: when a `PasteInterceptor` is
//! installed on the [`Reedline`](crate::Reedline) via
//! [`with_paste_interceptor`](crate::Reedline::with_paste_interceptor), a
//! bracketed paste calls [`PasteInterceptor::on_terminal_paste`] and an edit
//! that is a lone `PasteSystem` calls [`PasteInterceptor::on_system_paste`], and
//! reedline inserts whatever the hook decides (or nothing).
//!
//! The trait is intentionally generic (no application-specific concepts). For
//! `PasteSystem` the interceptor reads the clipboard itself (text and/or
//! image) — reedline does not pass the clipboard content in, because a host
//! that wants to reference-ify a paste typically needs the raw bytes anyway
//! (e.g. an image), which the default text-only `PasteSystem` path never
//! exposes.
//!
//! A paste that arrives as separate key events, on a terminal without
//! bracketed paste, reaches neither method; see
//! [`PasteBurstHook`](crate::PasteBurstHook) for that one.

/// What reedline should do after a `PasteInterceptor` handles a paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteAction {
    /// Insert this string into the buffer at the cursor (a placeholder token,
    /// or the raw pasted text if the host chose not to reference-ify it).
    InsertText(String),
    /// Insert nothing (e.g. empty clipboard, a read error, or the host stored
    /// the content out-of-band and wants no visible buffer change).
    Noop,
}

impl PasteAction {
    /// The edit that carries this action out, if any.
    pub(crate) fn into_edit(self) -> Option<crate::EditCommand> {
        match self {
            Self::InsertText(text) => Some(crate::EditCommand::InsertString(text)),
            Self::Noop => None,
        }
    }
}

/// A host hook that decides what a paste inserts. Every method has a default
/// that keeps reedline's own behavior, so a host implements only the paths it
/// cares about.
///
/// Must be `Send + Sync` because it is held behind an `Arc` on the `Reedline`
/// engine, which is moved across the read loop.
pub trait PasteInterceptor: Send + Sync {
    /// Called for a bracketed paste, with its line endings already turned into
    /// `\n`. The default inserts the text unchanged.
    ///
    /// It is called before the edit modes see the paste, so a paste that shares
    /// its batch with other input is intercepted all the same. It is not
    /// called while the paste goes into a search query, in reverse history
    /// search or a menu in [`InputMode::Diff`](crate::InputMode::Diff): a
    /// query is never submitted as a line, so nothing would expand what this
    /// returns. A paste that lands in a paste burst is coalesced with it and
    /// reaches [`PasteBurstHook::resolve_burst`](crate::PasteBurstHook::resolve_burst)
    /// instead.
    ///
    /// The default can return the text directly, since it is given, while
    /// [`on_system_paste`](Self::on_system_paste) has no text to fall back on
    /// and returns `None` for reedline's own read.
    fn on_terminal_paste(&self, text: &str) -> PasteAction {
        PasteAction::InsertText(text.to_owned())
    }

    /// Called when an edit consisting of a lone `EditCommand::PasteSystem`
    /// fires (`system_clipboard` feature only). The implementation reads the
    /// clipboard and decides what (if anything) to insert, or returns `None`
    /// for reedline's own clipboard read, which is the default.
    ///
    /// Key events of one batch are fused into one edit, so a `PasteSystem` that
    /// shares its batch with other edits (a key typed right before it) takes the
    /// default path instead.
    fn on_system_paste(&self) -> Option<PasteAction> {
        None
    }

    /// Optionally rewrite the buffer at submit — e.g. expand compact
    /// paste-reference placeholders to their full text (the compact form is
    /// only for composing).
    ///
    /// The returned string REPLACES the line: it is what the final repaint
    /// shows, what [`Signal::Success`](crate::Signal::Success) hands back,
    /// and what goes into history. Return `None` to leave the buffer unchanged
    /// (the default). Must be cheap and side-effect-free w.r.t. any
    /// out-of-band store (read-only): the host's own submit path still
    /// consumes the store.
    ///
    /// It runs once the line is accepted, so a [`Validator`](crate::Validator)
    /// has judged the unexpanded buffer, while the history exclusion prefix is
    /// checked against the expansion.
    fn expand_on_submit(&self, _buffer: &str) -> Option<String> {
        None
    }
}
