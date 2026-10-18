//! Painter tests asserting on what reaches the screen, through
//! [`TestScreen`], rather than on the bytes the painter emits.

use super::*;
use crate::painting::test_screen::TestScreen;
use crate::PromptHistorySearch;
use pretty_assertions::assert_eq;
use std::borrow::Cow;

/// A prompt drawing fixed strings. Lines are built through
/// [`PromptLines::new`] from it, as the engine builds them, so a new field on
/// `PromptLines` does not reach these tests.
#[derive(Default)]
struct FixedPrompt {
    left: &'static str,
    indicator: &'static str,
    right: &'static str,
    right_on_last_line: bool,
}

impl FixedPrompt {
    fn new(left: &'static str, indicator: &'static str) -> Self {
        Self {
            left,
            indicator,
            ..Self::default()
        }
    }

    fn with_right(mut self, right: &'static str, on_last_line: bool) -> Self {
        self.right = right;
        self.right_on_last_line = on_last_line;
        self
    }
}

impl Prompt for FixedPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        self.left.into()
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        self.right.into()
    }

    fn render_prompt_indicator(&self, _prompt_mode: PromptEditMode) -> Cow<'_, str> {
        self.indicator.into()
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        "".into()
    }

    fn render_prompt_history_search_indicator(
        &self,
        _history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        "".into()
    }

    fn right_prompt_on_last_line(&self) -> bool {
        self.right_on_last_line
    }
}

/// A painter wired to a [`TestScreen`] of the same size, with its prompt
/// anchored on `anchor_row` as if `initialize_prompt_position` had measured it.
///
/// `screen` shows everything the painter emitted. The painter's cursor
/// queries are answered by the [`W::screen`] writer, which has seen only what
/// was flushed, as a real terminal would have.
struct Session {
    painter: Painter,
    screen: TestScreen,
}

impl Session {
    fn new(width: u16, height: u16, anchor_row: u16) -> Self {
        let mut painter = Painter::new(W::screen(width, height));
        painter.terminal_size = (width, height);
        // Pinned rather than read from `TERM`, which differs between a
        // developer's shell and CI.
        painter.term_is_dumb = false;
        painter.prompt_start_row.mark_verified(anchor_row);
        Self {
            painter,
            screen: TestScreen::new(width, height),
        }
    }

    /// As [`Session::new`], with `output` already on screen above the anchor,
    /// left there by the host before the prompt.
    fn after_output(width: u16, height: u16, output: &[&str]) -> Self {
        let rows = u16::try_from(output.len()).expect("a test prints a few rows");
        let mut session = Self::new(width, height, rows);
        for line in output {
            session.host_output(line.as_bytes());
            session.host_output(b"\r\n");
        }
        session
    }

    /// Bytes the host writes to the terminal itself, past the painter, as an
    /// idle callback or a command run between prompts does.
    fn host_output(&mut self, bytes: &[u8]) {
        self.screen.feed(bytes);
        self.painter.stdout.terminal_screen().feed(bytes);
    }

    /// Paint `prompt` with the cursor between `before` and `after`.
    fn paint(&mut self, prompt: &FixedPrompt, before: &str, after: &str) {
        let lines = Self::lines(prompt, before, after);
        self.painter
            .repaint_buffer(prompt, &lines, PromptEditMode::Default, None, false, &None)
            .expect("repaint_buffer failed");
        self.screen.sync(self.painter.stdout.captured());
    }

    /// The lines [`Session::paint`] paints for the same arguments.
    fn lines<'p>(prompt: &'p FixedPrompt, before: &'p str, after: &'p str) -> PromptLines<'p> {
        PromptLines::new(prompt, PromptEditMode::Default, None, before, after, "")
    }

    /// The buffer offset the painter maps a click on `(column, row)` to, from
    /// the layout of the last paint, which must have had the same arguments.
    fn click(
        &self,
        prompt: &FixedPrompt,
        before: &str,
        after: &str,
        column: u16,
        row: u16,
    ) -> Option<usize> {
        let lines = Self::lines(prompt, before, after);
        let layout = self.painter.last_layout.as_ref().expect("painted before");
        let snapshot = self
            .painter
            .render_snapshot(&lines, None, before, after, layout);
        self.painter.screen_to_buffer_offset(&snapshot, column, row)
    }

    /// The painter's half of a buffer editor round trip, as `open_editor`
    /// does it: record the state, let the editor have the tty, here
    /// `editor_output` written past the painter, then re-anchor from the
    /// recorded state. The engine repaints the edited buffer after; a test
    /// does that with [`Session::paint`].
    fn run_editor(&mut self, editor_output: &[u8]) {
        let suspended = self.painter.state_before_suspension();
        self.painter.invalidate_prompt_start_row();
        self.host_output(editor_output);
        let size = self.painter.terminal_size;
        self.painter
            .initialize_prompt_position_with_size(size, Some(&suspended))
            .expect("initialize_prompt_position failed");
    }

    /// Submit what was painted last: the engine's exit paint, after which
    /// the host has the terminal below the input.
    fn submit(&mut self) {
        self.painter
            .move_cursor_to_end()
            .expect("move_cursor_to_end failed");
        self.screen.sync(self.painter.stdout.captured());
    }

    /// The next `read_line` after a submit: a fresh prompt, no state to
    /// re-use.
    fn next_prompt(&mut self) {
        let size = self.painter.terminal_size;
        self.painter
            .initialize_prompt_position_with_size(size, None)
            .expect("initialize_prompt_position failed");
    }

    /// Commit `messages` above the prompt block, as the external printer
    /// does. The engine repaints right after; a test does that with
    /// [`Session::paint`].
    fn commit(&mut self, messages: &[&str]) {
        self.painter
            .print_external_message(messages.iter().map(|m| (*m).to_owned()).collect())
            .expect("print_external_message failed");
        self.screen.sync(self.painter.stdout.captured());
    }

    /// Visible rows and scrollback together, oldest first, trailing blank
    /// rows dropped: everything the user can still scroll back to.
    fn history(&mut self) -> Vec<String> {
        let mut rows = self.screen.scrollback_rows();
        rows.extend(self.screen.rows());
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows
    }
}

#[test]
fn paints_below_the_host_output_without_touching_it() {
    let mut session = Session::after_output(20, 6, &["out1", "out2"]);

    session.paint(&FixedPrompt::new("> ", ""), "hello", "");

    assert_eq!(session.screen.row(0), "out1");
    assert_eq!(session.screen.row(1), "out2");
    assert_eq!(session.screen.row(2), "> hello");
    assert_eq!(session.screen.cursor(), (7, 2));
    assert!(session.screen.cursor_visible());
    assert_eq!(session.screen.scrolled(), 0);
}

#[test]
fn cursor_sits_between_the_text_before_and_after_it() {
    let mut session = Session::new(20, 6, 1);

    session.paint(&FixedPrompt::new("> ", ""), "hel", "lo");

    assert_eq!(session.screen.row(1), "> hello");
    assert_eq!(session.screen.cursor(), (5, 1));
}

#[test]
fn repaint_draws_over_the_previous_frame() {
    let mut session = Session::new(20, 6, 1);
    let prompt = FixedPrompt::new("> ", "");

    session.paint(&prompt, "a longer line", "");
    session.paint(&prompt, "short", "");

    assert_eq!(session.screen.row(1), "> short");
    assert_eq!(session.screen.row(2), "");
    assert_eq!(session.screen.scrolled(), 0);
}

// #1141: text ending exactly on the margin leaves the terminal's wrap pending,
// and terminals disagree about restoring that state. The cursor belongs on the
// next row's home column, placed there absolutely.
#[test]
fn text_filling_the_width_puts_the_cursor_on_the_next_row() {
    let mut session = Session::new(10, 6, 1);

    session.paint(&FixedPrompt::new("> ", ""), "abcdefgh", "");

    assert_eq!(session.screen.row(1), "> abcdefgh");
    assert_eq!(session.screen.cursor(), (0, 2));
}

#[test]
fn right_prompt_on_last_line_of_a_multiline_prompt() {
    let mut session = Session::new(20, 6, 1);
    let prompt = FixedPrompt::new("abc\n", "> ").with_right("R", true);

    session.paint(&prompt, "hi", "");

    assert_eq!(session.screen.row(1), "abc");
    assert_eq!(session.screen.row(2), format!("> hi{}R", " ".repeat(15)));
    assert_eq!(session.screen.cursor(), (4, 2));
}

// The commit starts where the painter says the block starts, erases from
// there, and prints the messages in its place, so nothing of the old block
// survives under them.
#[test]
fn external_messages_replace_the_block_at_the_anchor() {
    let mut session = Session::new(20, 10, 5);

    session.paint(&FixedPrompt::new("> ", ""), "old", "");
    session.commit(&["one", "two"]);

    assert_eq!(session.screen.rows()[4..8], ["", "one", "two", ""]);
    assert_eq!(
        session.painter.prompt_start_row,
        PromptStartRow::Verified(7)
    );
}

// The case from a real terminal: a left prompt long enough that the first row
// wraps, and a message landing mid-edit. The old path moved up from the cursor
// by a byte count and left a copy of the prompt row above each batch. The
// message commits above the block, and exactly one prompt is drawn under it.
#[test]
fn external_messages_commit_above_the_prompt_and_leave_nothing_behind() {
    let mut session = Session::new(20, 6, 0);
    let prompt = FixedPrompt::new("~/project>", "");

    session.paint(&prompt, "some things!", "");
    session.commit(&["msg"]);
    session.paint(&prompt, "some things!", "");

    // The prompt and buffer wrap at 20 columns onto a second row.
    assert_eq!(
        session.screen.rows()[..4],
        ["msg", "~/project>some thing", "s!", ""]
    );
    assert_eq!(
        session.painter.prompt_start_row,
        PromptStartRow::Verified(1)
    );
}

// An idle callback had the tty and scrolled the prompt up, leaving the cursor
// on its new row. Messages arriving next start where the repaint will find
// the block, so the scrolled copy is replaced, not left above them.
#[test]
fn external_messages_after_an_idle_callback_scrolled_the_prompt() {
    let mut session = Session::new(20, 10, 5);
    let prompt = FixedPrompt::new("> ", "");
    session.paint(&prompt, "abc", "");

    // Three rows up, the cursor on the prompt's row 2.
    session.host_output(b"\x1b[3S\x1b[3;1H");
    // What the engine does after every idle callback.
    session.painter.invalidate_prompt_start_row();
    session.commit(&["msg"]);
    session.paint(&prompt, "abc", "");

    assert_eq!(session.screen.rows()[..5], ["", "", "msg", "> abc", ""]);
    assert_eq!(
        session.painter.prompt_start_row,
        PromptStartRow::Verified(3)
    );
}

// A message wider than the screen takes the rows it wraps onto, and the
// prompt goes below all of them.
#[test]
fn a_wrapped_external_message_pushes_the_prompt_below_its_rows() {
    let mut session = Session::new(20, 6, 2);
    let prompt = FixedPrompt::new("> ", "");

    session.paint(&prompt, "", "");
    session.commit(&[&"x".repeat(30)]);
    session.paint(&prompt, "", "");

    assert_eq!(session.screen.row(2), "x".repeat(20));
    assert_eq!(session.screen.row(3), "x".repeat(10));
    assert_eq!(session.screen.row(4), ">");
    assert_eq!(
        session.painter.prompt_start_row,
        PromptStartRow::Verified(4)
    );
}

// Messages arriving at the bottom of the screen scroll the earlier ones into
// history in order, and the prompt never does.
#[test]
fn external_messages_at_the_bottom_scroll_into_history_in_order() {
    let mut session = Session::new(20, 4, 1);
    session.painter.bottom_confirmed_at = Some(4);
    let prompt = FixedPrompt::new("> ", "");

    session.paint(&prompt, "", "");
    for msg in ["m1", "m2", "m3", "m4", "m5"] {
        session.commit(&[msg]);
        session.paint(&prompt, "", "");
    }

    assert_eq!(session.history(), ["", "m1", "m2", "m3", "m4", "m5", ">"]);
}

// As above with the indicator folded into the left prompt. The row math
// counts rows with `str::lines()`, which yields no row after a trailing
// newline, so the prompt reads as one row: the right prompt lands a row too
// high, and the cursor column and buffer start the painter derives (used for
// menu placement and click mapping) are measured from `abc`, not the empty
// row the buffer is on.
#[test]
#[ignore = "row math reads a trailing newline as no row"]
fn right_prompt_on_last_line_after_a_prompt_ending_in_newline() {
    let mut session = Session::new(20, 6, 1);
    let prompt = FixedPrompt::new("abc\n", "").with_right("R", true);

    session.paint(&prompt, "hi", "");

    assert_eq!(session.screen.row(1), "abc");
    assert_eq!(session.screen.row(2), format!("hi{}R", " ".repeat(17)));
    assert_eq!(session.screen.cursor(), (2, 2));
    let painter_column = Session::lines(&prompt, "hi", "").cursor_pos(20).0;
    assert_eq!(painter_column, session.screen.cursor().0);
    // The `i` on screen.
    assert_eq!(session.click(&prompt, "hi", "", 1, 2), Some(1));
}

// A buffer taller than the screen is drawn as a viewport onto its tail. Which
// rows scroll off is decided by `compute_layout` counting `str::lines()`, so a
// single line wrapping past the bottom reads as fitting: the paint emits one
// row too many and the terminal scrolls, on every paint.
#[test]
#[ignore = "compute_layout counts logical lines, not wrapped rows"]
fn large_buffer_of_one_wrapped_line_stays_on_screen() {
    let mut session = Session::new(80, 5, 0);
    let prompt = FixedPrompt::new("> ", "");
    let buffer = "x".repeat(400);

    session.paint(&prompt, &buffer, "");
    let scrolled_by_first_paint = session.screen.scrolled();
    session.paint(&prompt, &buffer, "");

    // The first paint may scroll to make room; a repaint of the same buffer
    // has nothing new to make room for.
    assert_eq!(session.screen.scrolled(), scrolled_by_first_paint);
    for row in 0..4 {
        assert_eq!(session.screen.row(row), "x".repeat(80));
    }
    assert_eq!(session.screen.row(4), "xx");
    assert_eq!(session.screen.cursor(), (2, 4));
}

// Buffer editor round trips: the painter records its state, the editor has
// the tty, and the prompt is re-anchored from that state. An editor that left
// the main screen alone gets the old rows back; one that printed gets a fresh
// prompt below its output, the old one left as the record. #1106, #1196 and
// #824 (nushell#13240) were each a prompt left behind on that path.

const QUIET_EDITOR: &[u8] = b"";
/// What vim or nano leave on the main screen: an alternate screen, entered
/// and left again.
const ALTERNATE_SCREEN_EDITOR: &[u8] = b"\x1b[?1049h\x1b[2J\x1b[Hediting\x1b[?1049l";

/// Rows holding a prompt, to catch a copy left above the live one.
fn prompt_rows(session: &Session) -> usize {
    session
        .screen
        .rows()
        .iter()
        .filter(|row| row.starts_with("> "))
        .count()
}

// #1106: an editor that wrote nothing used to get a new prompt a row below,
// under the old line, since the cursor sat past the buffer when re-anchoring.
#[test]
fn quiet_editor_redraws_the_prompt_in_place() {
    let mut session = Session::after_output(30, 8, &["out"]);
    let prompt = FixedPrompt::new("> ", "");
    session.paint(&prompt, "echo hello", "");

    session.run_editor(QUIET_EDITOR);
    session.paint(&prompt, "echo hello world", "");

    assert_eq!(
        session.screen.rows()[..3],
        ["out", "> echo hello world", ""]
    );
    assert_eq!(prompt_rows(&session), 1);
}

// #1196: on the bottom row the old range alone cannot tell a quiet editor from
// one that scrolled, so the unmoved cursor decides. Quiet means in place.
#[test]
fn quiet_editor_redraws_a_bottom_row_prompt_in_place() {
    let mut session = Session::after_output(30, 6, &["1", "2", "3", "4", "5"]);
    let prompt = FixedPrompt::new("> ", "");
    session.paint(&prompt, "echo hello", "");

    session.run_editor(QUIET_EDITOR);
    session.paint(&prompt, "echo hello world", "");

    assert_eq!(session.screen.row(4), "5");
    assert_eq!(session.screen.row(5), "> echo hello world");
    assert_eq!(prompt_rows(&session), 1);
    assert_eq!(session.screen.scrolled(), 0);
}

// Leaving the alternate screen puts the cursor back on the cell it left, so
// the round trip reads as quiet, on the bottom row too.
#[test]
fn alternate_screen_editor_redraws_a_bottom_row_prompt_in_place() {
    let mut session = Session::after_output(30, 6, &["1", "2", "3", "4", "5"]);
    let prompt = FixedPrompt::new("> ", "");
    session.paint(&prompt, "echo hello", "");

    session.run_editor(ALTERNATE_SCREEN_EDITOR);
    session.paint(&prompt, "echo hello world", "");

    assert_eq!(session.screen.row(5), "> echo hello world");
    assert_eq!(prompt_rows(&session), 1);
    assert!(!session.screen.rows().iter().any(|row| row == "editing"));
}

// An editor that printed on the main screen scrolled it: its output and the
// old prompt stay as the record, and the edited buffer gets a new prompt.
// The output ends mid-row on the old prompt's bottom row, so re-using that
// row would paint over it.
#[test]
fn editor_that_printed_keeps_its_output_above_a_new_prompt() {
    let mut session = Session::after_output(30, 6, &["1", "2", "3", "4", "5"]);
    let prompt = FixedPrompt::new("> ", "");
    session.paint(&prompt, "echo hello", "");

    session.run_editor(b"\r\nediting...");
    session.paint(&prompt, "echo edited", "");

    assert_eq!(
        session.screen.rows()[3..],
        ["> echo hello", "editing...", "> echo edited"]
    );
}

// #824: multi-line text from the editor, then submitted. Every line shows
// once, the host's output follows, and the next prompt goes under it. The
// CRLF case is a file saved by a Windows editor, which reaches the buffer
// unchanged.
#[rstest::rstest]
#[case::lf("echo one\necho two\necho three")]
#[case::crlf("echo one\r\necho two\r\necho three")]
fn multi_line_edit_submits_each_line_once(#[case] edited: &str) {
    let mut session = Session::after_output(30, 10, &["out"]);
    let prompt = FixedPrompt::new("> ", "");
    session.paint(&prompt, "echo hello", "");

    session.run_editor(QUIET_EDITOR);
    session.paint(&prompt, edited, "");
    session.submit();
    session.host_output(b"ran\r\n");
    session.next_prompt();
    session.paint(&prompt, "", "");

    assert_eq!(
        session.screen.rows()[..7],
        [
            "out",
            "> echo one",
            "echo two",
            "echo three",
            "ran",
            ">",
            ""
        ]
    );
}
