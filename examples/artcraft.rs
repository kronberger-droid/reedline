// Review and tag ArtCraft (https://getartcraft.com) media from a reedline prompt.
// cargo run --example artcraft
//
// The prompt shows one untagged media file at a time. Type tags separated by
// commas and press [Enter] to tag the file and move to the next one. [Tab]
// completes tags the account already has, an empty line skips the file, and
// `:help` lists the remaining commands.
//
// Without credentials the example runs on built-in sample data. To work on a
// real account, export the value of its `session` cookie as ARTCRAFT_SESSION.
// Requests are made with `curl`, so the example pulls in no HTTP crate.

use reedline::{
    default_emacs_keybindings, ColumnarMenu, Completer, CompletionResult, Emacs, KeyCode,
    KeyModifiers, MenuBuilder, Prompt, PromptEditMode, PromptHistorySearch,
    PromptHistorySearchStatus, Reedline, ReedlineEvent, ReedlineMenu, Signal, Span, Suggestion,
    DEFAULT_MULTILINE_INDICATOR,
};
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    collections::HashMap,
    env,
    io::{self, Write},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

const DEFAULT_API: &str = "https://api.storyteller.ai";

const INDICATOR: &str = "tag> ";

const COMMANDS: [(&str, &str); 7] = [
    (":back", "return to the previous file"),
    (":clear", "remove every tag from this file"),
    (":help", "show this list"),
    (":open", "open the file in the desktop's viewer"),
    (":quit", "stop reviewing"),
    (":skip", "leave this file as it is"),
    (":tags", "list the account's tags"),
];

#[derive(Clone)]
struct Tag {
    value: String,
    use_count: u64,
}

struct MediaFile {
    token: String,
    kind: String,
    title: Option<String>,
    size: Option<(u64, u64)>,
    url: String,
}

/// One page of a cursor-paged listing.
struct Page {
    files: Vec<MediaFile>,
    next: Option<String>,
}

/// What the review loop needs from ArtCraft.
///
/// Keeping it behind a trait lets the example run on sample data, and keeps
/// the loop free of transport details.
trait Backend {
    /// The account's media files that carry no tag yet, newest first.
    fn untagged(&mut self, cursor: Option<&str>) -> Result<Page, String>;
    /// Every tag the account has.
    fn tags(&mut self) -> Result<Vec<Tag>, String>;
    /// Add tags to a file and return the file's full tag set.
    fn add_tags(&mut self, token: &str, tags: &[String]) -> Result<Vec<Tag>, String>;
    fn clear_tags(&mut self, token: &str) -> Result<(), String>;
}

/// The `/v1/tags/*` endpoints of the ArtCraft API, reached through `curl`.
struct Http {
    base: String,
    session: String,
}

impl Http {
    /// GET `path`, or POST `body` to it, and return the reply once the server
    /// has marked it as a success.
    fn call(&self, path: &str, body: Option<&Value>) -> Result<Value, String> {
        // The request goes to curl as a config file on stdin. Passed as
        // arguments, the session cookie would be readable in the process list.
        let mut config = format!(
            "url = \"{}\"\nheader = \"Accept: application/json\"\nheader = \"Cookie: session={}\"\n",
            curl_quote(&format!("{}{path}", self.base)),
            curl_quote(&self.session),
        );
        if let Some(body) = body {
            config.push_str("header = \"Content-Type: application/json\"\n");
            config.push_str(&format!("data = \"{}\"\n", curl_quote(&body.to_string())));
        }

        let mut curl = Command::new("curl")
            .args(["--silent", "--show-error", "--max-time", "30"])
            .args(["--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("could not start curl: {err}"))?;
        if let Some(mut stdin) = curl.stdin.take() {
            stdin
                .write_all(config.as_bytes())
                .map_err(|err| format!("could not hand the request to curl: {err}"))?;
        }
        let output = curl
            .wait_with_output()
            .map_err(|err| format!("curl did not finish: {err}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }

        let reply: Value = serde_json::from_slice(&output.stdout)
            .map_err(|err| format!("the server did not answer with JSON: {err}"))?;
        if reply["success"] == true {
            Ok(reply)
        } else {
            Err(format!("the server refused the request: {reply}"))
        }
    }
}

impl Backend for Http {
    fn untagged(&mut self, cursor: Option<&str>) -> Result<Page, String> {
        let mut path = "/v1/tags/media_files/list_untagged?limit=25".to_string();
        if let Some(cursor) = cursor {
            path.push_str(&format!("&cursor={}", percent_encode(cursor)));
        }
        let reply = self.call(&path, None)?;
        Ok(Page {
            files: reply["media_files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(parse_file)
                .collect(),
            next: reply["maybe_cursor"].as_str().map(str::to_string),
        })
    }

    fn tags(&mut self) -> Result<Vec<Tag>, String> {
        let mut tags = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut path = "/v1/tags/list?limit=100".to_string();
            if let Some(cursor) = &cursor {
                path.push_str(&format!("&cursor={}", percent_encode(cursor)));
            }
            let reply = self.call(&path, None)?;
            tags.extend(parse_tags(&reply));
            cursor = reply["maybe_cursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                return Ok(tags);
            }
        }
    }

    fn add_tags(&mut self, token: &str, tags: &[String]) -> Result<Vec<Tag>, String> {
        let path = format!("/v1/tags/media_file/add/{}", percent_encode(token));
        let reply = self.call(&path, Some(&json!({ "maybe_tags_list": tags })))?;
        Ok(parse_tags(&reply))
    }

    fn clear_tags(&mut self, token: &str) -> Result<(), String> {
        let path = format!("/v1/tags/media_file/clear/{}", percent_encode(token));
        self.call(&path, Some(&json!({}))).map(|_| ())
    }
}

fn parse_tags(reply: &Value) -> Vec<Tag> {
    reply["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tag| {
            Some(Tag {
                value: tag["tag_value"].as_str()?.to_string(),
                use_count: tag["use_count"].as_u64().unwrap_or(0),
            })
        })
        .collect()
}

fn parse_file(file: &Value) -> Option<MediaFile> {
    Some(MediaFile {
        token: file["token"].as_str()?.to_string(),
        kind: file["media_type"].as_str().unwrap_or("file").to_string(),
        title: file["maybe_title"]
            .as_str()
            .or(file["maybe_original_filename"].as_str())
            .map(str::to_string),
        size: file["maybe_frame_width"]
            .as_u64()
            .zip(file["maybe_frame_height"].as_u64()),
        url: file["media_links"]["cdn_url"].as_str()?.to_string(),
    })
}

/// Escape a value for a double-quoted parameter in a curl config file.
fn curl_quote(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// An account that exists only in memory, for trying the prompt out.
struct Sample {
    files: Vec<MediaFile>,
    tags: Vec<Tag>,
    tagged: HashMap<String, Vec<String>>,
}

impl Sample {
    fn new() -> Self {
        let file = |token: &str, kind: &str, title: &str, size| MediaFile {
            token: token.to_string(),
            kind: kind.to_string(),
            title: Some(title.to_string()),
            size,
            url: format!("https://cdn.example.invalid/media/{token}"),
        };
        let tag = |value: &str, use_count| Tag {
            value: value.to_string(),
            use_count,
        };
        Self {
            files: vec![
                file("m_7q2k", "png", "harbour at dusk", Some((1536, 1024))),
                file("m_c81x", "png", "robot portrait", Some((1024, 1024))),
                file("m_03ve", "mp4", "orbit shot, take 3", Some((1920, 1080))),
                file("m_p5ah", "jpg", "moodboard scan", Some((2048, 1365))),
                file("m_zz90", "glb", "low-poly lighthouse", None),
            ],
            tags: vec![
                tag("Sci-Fi", 41),
                tag("landscape", 17),
                tag("portrait", 12),
                tag("reference", 9),
                tag("reject", 30),
                tag("wallpaper", 5),
            ],
            tagged: HashMap::new(),
        }
    }
}

impl Backend for Sample {
    fn untagged(&mut self, _cursor: Option<&str>) -> Result<Page, String> {
        Ok(Page {
            files: std::mem::take(&mut self.files),
            next: None,
        })
    }

    fn tags(&mut self) -> Result<Vec<Tag>, String> {
        Ok(self.tags.clone())
    }

    fn add_tags(&mut self, token: &str, tags: &[String]) -> Result<Vec<Tag>, String> {
        let on_file = self.tagged.entry(token.to_string()).or_default();
        for value in tags {
            // Like the server, treat tags that differ only in case as one.
            if on_file.iter().any(|have| have.eq_ignore_ascii_case(value)) {
                continue;
            }
            match self
                .tags
                .iter_mut()
                .find(|tag| tag.value.eq_ignore_ascii_case(value))
            {
                Some(tag) => {
                    tag.use_count += 1;
                    on_file.push(tag.value.clone());
                }
                None => {
                    self.tags.push(Tag {
                        value: value.clone(),
                        use_count: 1,
                    });
                    on_file.push(value.clone());
                }
            }
        }
        Ok(self
            .tags
            .iter()
            .filter(|tag| on_file.contains(&tag.value))
            .cloned()
            .collect())
    }

    fn clear_tags(&mut self, token: &str) -> Result<(), String> {
        for value in self.tagged.remove(token).unwrap_or_default() {
            if let Some(tag) = self.tags.iter_mut().find(|tag| tag.value == value) {
                tag.use_count = tag.use_count.saturating_sub(1);
            }
        }
        Ok(())
    }
}

/// Completes commands after a leading `:`, and otherwise the tag being typed.
///
/// A line is a comma-separated list, so only the text after the last comma is
/// matched and replaced. The tag list is shared with the review loop, which
/// adds the tags created along the way.
struct TagCompleter {
    known: Arc<Mutex<Vec<Tag>>>,
}

impl Completer for TagCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
        let typed = &line[..pos];
        if typed.starts_with(':') {
            let commands: Vec<Suggestion> = COMMANDS
                .iter()
                .filter(|(name, _)| name.starts_with(typed))
                .map(|(name, about)| Suggestion {
                    value: name.to_string(),
                    description: Some(about.to_string()),
                    span: Span::new(0, pos),
                    ..Suggestion::default()
                })
                .collect();
            return CompletionResult::fresh(commands);
        }

        let after_comma = typed.rfind(',').map_or(0, |comma| comma + 1);
        let start = pos - typed[after_comma..].trim_start().len();
        let wanted = typed[start..].to_lowercase();
        let known = self.known.lock().expect("the tag list lock is poisoned");
        let tags: Vec<Suggestion> = known
            .iter()
            .filter(|tag| tag.value.to_lowercase().starts_with(&wanted))
            .map(|tag| Suggestion {
                value: tag.value.clone(),
                description: Some(usage(tag.use_count)),
                span: Span::new(start, pos),
                ..Suggestion::default()
            })
            .collect();
        CompletionResult::fresh(tags)
    }
}

/// Shows the file under review above the input line.
struct ReviewPrompt {
    header: String,
}

impl Prompt for ReviewPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.header)
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_indicator(&self, _edit_mode: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed(INDICATOR)
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed(DEFAULT_MULTILINE_INDICATOR)
    }

    fn render_prompt_history_search_indicator(
        &self,
        history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        let prefix = match history_search.status {
            PromptHistorySearchStatus::Passing => "",
            PromptHistorySearchStatus::Failing => "failing ",
        };

        Cow::Owned(format!(
            "({}reverse-search: {}) ",
            prefix, history_search.term
        ))
    }
}

/// Describe a file in the lines above the input. The trailing newline puts the
/// indicator on a row of its own.
fn header(file: &MediaFile, position: usize, loaded: usize, more: bool, tags: &[String]) -> String {
    let mut header = format!(
        "[{position}/{loaded}{}] {}",
        if more { "+" } else { "" },
        file.kind
    );
    if let Some((width, height)) = file.size {
        header.push_str(&format!(" {width}x{height}"));
    }
    if let Some(title) = &file.title {
        header.push_str(&format!("  {title}"));
    }
    header.push_str(&format!("  ({})\n{}\n", file.token, file.url));
    if !tags.is_empty() {
        header.push_str(&format!("tags: {}\n", tags.join(", ")));
    }
    header
}

fn usage(use_count: u64) -> String {
    match use_count {
        1 => "on 1 file".to_string(),
        count => format!("on {count} files"),
    }
}

/// Fold tags the server just reported into the list the completer reads.
fn remember(known: &Mutex<Vec<Tag>>, reported: &[Tag]) {
    let mut known = known.lock().expect("the tag list lock is poisoned");
    for tag in reported {
        match known.iter_mut().find(|have| have.value == tag.value) {
            Some(have) => have.use_count = tag.use_count,
            None => known.push(tag.clone()),
        }
    }
}

fn open_in_viewer(url: &str) -> Result<(), String> {
    // The URL comes from the server, so only hand web links to the desktop.
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(format!("not a web link: {url}"));
    }
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("could not start xdg-open: {err}"))
}

fn main() -> io::Result<()> {
    let mut backend: Box<dyn Backend> = match env::var("ARTCRAFT_SESSION") {
        Ok(session) if !session.is_empty() => {
            let base = env::var("ARTCRAFT_API").unwrap_or_else(|_| DEFAULT_API.to_string());
            println!("Reviewing untagged media on {base}");
            Box::new(Http { base, session })
        }
        _ => {
            println!("ARTCRAFT_SESSION is not set, reviewing built-in sample data");
            Box::new(Sample::new())
        }
    };
    println!("Tags separated by commas, [Tab] completes, empty line skips, :help for more");

    let known = Arc::new(Mutex::new(Vec::new()));
    match backend.tags() {
        Ok(tags) => remember(&known, &tags),
        Err(err) => println!("could not load the account's tags: {err}"),
    }

    let mut keybindings = default_emacs_keybindings();
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::Menu("completion_menu".to_string()),
            ReedlineEvent::MenuNext,
        ]),
    );
    let mut line_editor = Reedline::create()
        .with_completer(Box::new(TagCompleter {
            known: Arc::clone(&known),
        }))
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(
            ColumnarMenu::default()
                .with_name("completion_menu")
                .with_columns(1)
                // The menu draws its marker where the indicator was.
                .with_marker(INDICATOR),
        )))
        // A prefix that fits one tag only is completed without a menu.
        .with_quick_completions(true)
        .with_edit_mode(Box::new(Emacs::new(keybindings)));

    let mut files: Vec<MediaFile> = Vec::new();
    // The tags this session put on each loaded file, shown when going back.
    let mut applied: Vec<Vec<String>> = Vec::new();
    let mut index = 0;
    // The cursor of a page still to fetch. The first page has none.
    let mut pending: Option<Option<String>> = Some(None);

    loop {
        if index == files.len() {
            let Some(cursor) = pending.take() else {
                println!("Nothing left to review.");
                break Ok(());
            };
            match backend.untagged(cursor.as_deref()) {
                Ok(page) => {
                    applied.extend(page.files.iter().map(|_| Vec::new()));
                    files.extend(page.files);
                    pending = page.next.map(Some);
                }
                Err(err) => {
                    println!("could not list untagged media: {err}");
                    break Ok(());
                }
            }
            continue;
        }

        let file = &files[index];
        let prompt = ReviewPrompt {
            header: header(
                file,
                index + 1,
                files.len(),
                pending.is_some(),
                &applied[index],
            ),
        };

        let buffer = match line_editor.read_line(&prompt)? {
            Signal::Success(buffer) => buffer,
            Signal::CtrlD | Signal::CtrlC(_) => {
                println!("\nAborted!");
                break Ok(());
            }
            _ => continue,
        };

        match buffer.trim() {
            "" | ":skip" => index += 1,
            ":back" => index = index.saturating_sub(1),
            ":quit" => break Ok(()),
            ":help" => {
                for (name, about) in COMMANDS {
                    println!("{name:<8} {about}");
                }
            }
            ":open" => {
                if let Err(err) = open_in_viewer(&file.url) {
                    println!("{err}");
                }
            }
            ":clear" => match backend.clear_tags(&file.token) {
                Ok(()) => applied[index].clear(),
                Err(err) => println!("could not clear the tags: {err}"),
            },
            ":tags" => match backend.tags() {
                Ok(tags) => {
                    for tag in &tags {
                        println!("{:<24} {}", tag.value, usage(tag.use_count));
                    }
                    remember(&known, &tags);
                }
                Err(err) => println!("could not load the account's tags: {err}"),
            },
            command if command.starts_with(':') => {
                println!("unknown command {command}, try :help");
            }
            line => {
                let tags: Vec<String> = line
                    .split(',')
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_string)
                    .collect();
                match backend.add_tags(&file.token, &tags) {
                    Ok(on_file) => {
                        remember(&known, &on_file);
                        applied[index] = on_file.into_iter().map(|tag| tag.value).collect();
                        println!("{} is now tagged {}", file.token, applied[index].join(", "));
                        index += 1;
                    }
                    Err(err) => println!("could not tag {}: {err}", file.token),
                }
            }
        }
    }
}
