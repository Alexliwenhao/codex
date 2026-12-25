//! Shared agent core for `codex-win7-lite` and `codex-win7-gui`.
//!
//! Why this exists: the main Codex workspace needs Rust 1.99 / edition 2024,
//! and Rust's standard library has required Windows 10 since Rust 1.78, so
//! the full Codex CLI cannot be built for Windows 7 today. This crate is
//! compiled with Rust 1.70 (whose std still supports Windows 7 SP1) and uses
//! only `std` + `serde_json` + WinHTTP (built into Windows 7).
//!
//! Shared configuration (loaded in this order, later wins):
//!   1. defaults
//!   2. `%USERPROFILE%\.codex-lite\config.ini` (written by the GUI / CLI)
//!   3. environment variables:
//!        CODEX_LITE_API_KEY  or OPENAI_API_KEY
//!        CODEX_LITE_BASE_URL or OPENAI_BASE_URL
//!        CODEX_LITE_MODEL    or OPENAI_MODEL
//!        CODEX_LITE_MAX_TURNS

pub mod winhttp;

use serde_json::json;
use serde_json::Value;
use std::env;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::ChildStderr;
use std::process::ChildStdout;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";
pub const MAX_TOOL_OUTPUT_CHARS: usize = 16 * 1024;
pub const SHELL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
pub struct Config {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub max_turns: usize,
    pub cwd: PathBuf,
}

#[derive(Default)]
struct StoredConfig {
    api_key: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    workspace: Option<String>,
}

fn config_file_path() -> Option<PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(|home| PathBuf::from(home).join(".codex-lite").join("config.ini"))
}

fn parse_stored_config(text: &str) -> StoredConfig {
    let mut stored = StoredConfig::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "api_key" => stored.api_key = Some(value),
            "base_url" => stored.base_url = Some(value),
            "model" => stored.model = Some(value),
            "workspace" => stored.workspace = Some(value),
            _ => {}
        }
    }
    stored
}

fn load_stored_config() -> StoredConfig {
    let Some(path) = config_file_path() else {
        return StoredConfig::default();
    };
    match std::fs::read_to_string(path) {
        Ok(text) => parse_stored_config(&text),
        Err(_) => StoredConfig::default(),
    }
}

impl Config {
    pub fn from_env() -> Self {
        let stored = load_stored_config();
        let mut cwd = stored
            .workspace
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        if !cwd.is_absolute() {
            if let Ok(current) = env::current_dir() {
                cwd = current.join(cwd);
            }
        }
        let mut config = Config {
            api_key: stored.api_key.unwrap_or_default(),
            base_url: stored
                .base_url
                .unwrap_or_else(|| DEFAULT_BASE_URL.to_string()),
            model: stored.model.unwrap_or_else(|| DEFAULT_MODEL.to_string()),
            max_turns: 12,
            cwd,
        };

        if let Ok(value) =
            env::var("CODEX_LITE_API_KEY").or_else(|_| env::var("OPENAI_API_KEY"))
        {
            config.api_key = value;
        }
        if let Ok(value) = env::var("CODEX_LITE_BASE_URL").or_else(|_| env::var("OPENAI_BASE_URL"))
        {
            if !value.trim().is_empty() {
                config.base_url = value;
            }
        }
        if let Ok(value) = env::var("CODEX_LITE_MODEL").or_else(|_| env::var("OPENAI_MODEL")) {
            if !value.trim().is_empty() {
                config.model = value;
            }
        }
        if let Ok(value) = env::var("CODEX_LITE_MAX_TURNS") {
            if let Ok(turns) = value.parse::<usize>() {
                if turns > 0 {
                    config.max_turns = turns;
                }
            }
        }
        config
    }

    /// Persist the current settings to `%USERPROFILE%\.codex-lite\config.ini`.
    pub fn save(&self) -> std::io::Result<()> {
        let path = config_file_path().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "neither USERPROFILE nor HOME is set",
            )
        })?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = format!(
            "api_key={}\nbase_url={}\nmodel={}\nworkspace={}\n",
            self.api_key,
            self.base_url,
            self.model,
            self.cwd.display()
        );
        std::fs::write(path, content)
    }

    pub fn chat_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }
}

/// Events emitted while a model turn runs. The CLI prints them; the GUI
/// forwards them to the window thread.
pub enum TurnEvent {
    AssistantText(String),
    ToolCommand(String),
    ToolResult(String),
}

pub fn system_message(cwd: &Path) -> Value {
    json!({
        "role": "system",
        "content": format!(
            "You are Codex (codex-win7-lite), a command-line coding agent running on Windows. \
             You can inspect and modify the workspace by calling the `shell` tool, which runs \
             commands with `cmd.exe /D /C` in the workspace directory and returns the exit code, \
             stdout and stderr. Use the shell tool when you need to read files, run builds or tests, \
             or change files. Be concise and always end with a direct answer for the user. \
             Workspace directory: {}",
            cwd.display()
        )
    })
}

fn shell_tool_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "shell",
            "description": "Run a command with cmd.exe /D /C in the workspace directory. Returns exit code, stdout and stderr (truncated if very long).",
            "parameters": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "The cmd.exe command line to execute, e.g. `dir` or `git status`."
                    }
                },
                "required": ["command"]
            }
        }
    })
}

/// Run one model turn (which may call the `shell` tool several times) and
/// report progress through `on_event`.
pub fn run_turn_with<F: FnMut(TurnEvent)>(
    config: &Config,
    messages: &mut Vec<Value>,
    prompt: &str,
    mut on_event: F,
) -> Result<(), String> {
    messages.push(json!({"role": "user", "content": prompt}));

    for _turn in 0..config.max_turns {
        let response = call_model(config, messages)?;
        let message = extract_message(&response)?;
        let content_text = message_content_text(message.get("content"));
        let tool_calls = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let trimmed_content = content_text.trim();
        if !trimmed_content.is_empty() {
            on_event(TurnEvent::AssistantText(trimmed_content.to_string()));
        }

        if tool_calls.is_empty() {
            messages.push(json!({"role": "assistant", "content": content_text}));
            return Ok(());
        }

        let assistant_content = if content_text.is_empty() {
            Value::Null
        } else {
            Value::String(content_text)
        };
        messages.push(json!({
            "role": "assistant",
            "content": assistant_content,
            "tool_calls": tool_calls
        }));

        for (position, call) in tool_calls.iter().enumerate() {
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{position}"));
            let name = call
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let arguments = call
                .get("function")
                .and_then(|function| function.get("arguments"))
                .and_then(Value::as_str)
                .unwrap_or("");

            let result = if name == "shell" {
                match parse_shell_arguments(arguments) {
                    Ok(command) => {
                        on_event(TurnEvent::ToolCommand(command.clone()));
                        run_shell(&command, &config.cwd)
                    }
                    Err(error) => format!("error: {error}"),
                }
            } else {
                format!("error: unknown tool `{name}` (only `shell` is available)")
            };

            on_event(TurnEvent::ToolResult(result.clone()));
            messages.push(json!({
                "role": "tool",
                "tool_call_id": id,
                "content": result
            }));
        }
    }

    Err(format!(
        "reached the maximum of {} model turns without a final answer (raise --max-turns or simplify the task)",
        config.max_turns
    ))
}

/// Run one turn and print events to stdout/stderr (used by the CLI).
pub fn run_turn(config: &Config, messages: &mut Vec<Value>, prompt: &str) -> Result<(), String> {
    run_turn_with(config, messages, prompt, |event| match event {
        TurnEvent::AssistantText(text) => {
            // Windows 7 conhost.exe does not interpret ANSI/VT escape codes, so
            // strip them unless an ANSI-capable wrapper (ConEmu/ANSICON) is active.
            if ansi_wrapper_present() {
                println!("{text}");
            } else {
                println!("{}", strip_ansi(&text));
            }
            let _ = std::io::stdout().flush();
        }
        TurnEvent::ToolCommand(command) => eprintln!("$ {command}"),
        TurnEvent::ToolResult(_) => {}
    })
}

fn call_model(config: &Config, messages: &[Value]) -> Result<Value, String> {
    let payload = json!({
        "model": config.model,
        "messages": messages,
        "tools": [shell_tool_schema()],
        "tool_choice": "auto",
        "stream": false
    });

    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Accept".to_string(), "application/json".to_string()),
    ];
    if !config.api_key.is_empty() {
        headers.push((
            "Authorization".to_string(),
            format!("Bearer {}", config.api_key),
        ));
    }

    let body = payload.to_string();
    let (status, response_body) = winhttp::post_json(&config.chat_url(), &headers, &body)?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "API request to {} failed with HTTP {status}: {}",
            config.chat_url(),
            truncate(&response_body, 2000)
        ));
    }

    serde_json::from_str(&response_body).map_err(|error| {
        format!(
            "API returned invalid JSON: {error}; body: {}",
            truncate(&response_body, 500)
        )
    })
}

fn extract_message(response: &Value) -> Result<Value, String> {
    response
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .cloned()
        .ok_or_else(|| {
            format!(
                "API response did not contain choices[0].message (check that the endpoint is OpenAI Chat Completions compatible): {}",
                truncate(&response.to_string(), 500)
            )
        })
}

fn message_content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn parse_shell_arguments(arguments: &str) -> Result<String, String> {
    let parsed: Value = serde_json::from_str(arguments).map_err(|error| {
        format!(
            "invalid shell arguments JSON: {error} (got {})",
            truncate(arguments, 300)
        )
    })?;
    if let Some(command) = parsed.get("command").and_then(Value::as_str) {
        return Ok(command.to_string());
    }
    if let Some(command) = parsed.get("cmd").and_then(Value::as_str) {
        return Ok(command.to_string());
    }
    Err(format!(
        "shell arguments are missing string field `command` (got {})",
        truncate(arguments, 300)
    ))
}

fn read_all<R: Read>(reader: Option<R>) -> String {
    let mut bytes = Vec::new();
    if let Some(mut reader) = reader {
        let _ = reader.read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Run a command through `cmd.exe /D /C` in `cwd`, returning a compact report
/// (exit code, stdout, stderr) suitable to feed back to the model.
pub fn run_shell(command: &str, cwd: &Path) -> String {
    let mut cmd = Command::new("cmd.exe");
    cmd.arg("/D")
        .arg("/C")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => return format!("failed to start cmd.exe: {error}"),
    };

    let stdout_reader: Option<ChildStdout> = child.stdout.take();
    let stderr_reader: Option<ChildStderr> = child.stderr.take();
    let stdout_thread = std::thread::spawn(move || read_all(stdout_reader));
    let stderr_thread = std::thread::spawn(move || read_all(stderr_reader));

    let start = Instant::now();
    let mut timed_out = false;
    let mut exit_code: Option<i32> = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = Some(status.code().unwrap_or(-1));
                break;
            }
            Ok(None) => {
                if start.elapsed() > SHELL_TIMEOUT {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return format!("failed while waiting for command: {error}");
            }
        }
    }

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();

    let mut report = String::new();
    if timed_out {
        report.push_str(&format!(
            "command timed out after {} seconds and was killed\n",
            SHELL_TIMEOUT.as_secs()
        ));
    }
    match exit_code {
        Some(code) => report.push_str(&format!("exit_code: {code}\n")),
        None => report.push_str("exit_code: unavailable\n"),
    }
    report.push_str("stdout:\n");
    report.push_str(&truncate(&stdout, MAX_TOOL_OUTPUT_CHARS));
    if !report.ends_with('\n') {
        report.push('\n');
    }
    report.push_str("stderr:\n");
    report.push_str(&truncate(&stderr, MAX_TOOL_OUTPUT_CHARS));
    report
}

pub fn ansi_wrapper_present() -> bool {
    env::var("ConEmuANSI")
        .map(|value| value.eq_ignore_ascii_case("ON"))
        .unwrap_or(false)
        || env::var_os("ANSICON").is_some()
}

/// Remove ANSI/VT escape sequences (CSI, OSC and two-byte escapes) so output
/// stays readable in Windows 7's conhost.exe, which has no VT processing.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('[') => {
                // Control Sequence Introducer: ESC [ parameters intermediates final
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                // Operating System Command: ESC ] ... BEL or ESC \
                let mut previous_esc = false;
                for c in chars.by_ref() {
                    if c == '\u{07}' || (previous_esc && c == '\\') {
                        break;
                    }
                    previous_esc = c == '\u{1b}';
                }
            }
            Some(_) => {} // two-byte escape
            None => break,
        }
    }
    out
}

pub fn truncate(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n...[truncated]", &value[..end])
}

pub fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

pub fn describe_build(build: u32) -> &'static str {
    if build >= 22_000 {
        "Windows 11 or newer"
    } else if build >= 10_240 {
        "Windows 10"
    } else if build >= 9_200 {
        "Windows 8 / 8.1"
    } else if build >= 7_600 {
        "Windows 7"
    } else {
        "older Windows"
    }
}

#[cfg(windows)]
pub fn windows_build_number() -> Option<u32> {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform_id: u32,
        csd_version: [u16; 128],
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }

    let mut info = OsVersionInfoW {
        size: std::mem::size_of::<OsVersionInfoW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform_id: 0,
        csd_version: [0; 128],
    };
    // SAFETY: `info` is a properly sized, writable OSVERSIONINFOW buffer.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status == 0 {
        Some(info.build)
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn windows_build_number() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_keeps_short_strings_and_marks_long_ones() {
        assert_eq!(truncate("hello", 10), "hello");
        let truncated = truncate("0123456789", 4);
        assert!(truncated.starts_with("0123"));
        assert!(truncated.ends_with("...[truncated]"));
    }

    #[test]
    fn parses_shell_tool_arguments() {
        assert_eq!(
            parse_shell_arguments(r#"{"command":"dir /b"}"#).unwrap(),
            "dir /b"
        );
        assert_eq!(
            parse_shell_arguments(r#"{"cmd":"echo hi"}"#).unwrap(),
            "echo hi"
        );
        assert!(parse_shell_arguments("{}").is_err());
        assert!(parse_shell_arguments("not json").is_err());
    }

    #[test]
    fn extracts_string_and_array_content() {
        assert_eq!(
            message_content_text(Some(&json!("plain text"))),
            "plain text"
        );
        assert_eq!(
            message_content_text(Some(&json!([
                {"type": "text", "text": "a"},
                {"type": "text", "text": "b"}
            ]))),
            "ab"
        );
        assert_eq!(message_content_text(None), "");
    }

    #[test]
    fn strips_ansi_escape_sequences_for_conhost() {
        let esc = '\u{1b}';
        assert_eq!(
            strip_ansi(&format!("{esc}[31mred{esc}[0m and {esc}[1;32mplain{esc}[0m")),
            "red and plain"
        );
        assert_eq!(
            strip_ansi(&format!("title{esc}]0;ignored\u{07} next")),
            "title next"
        );
        assert_eq!(strip_ansi("no escapes"), "no escapes");
    }

    #[test]
    fn describes_known_windows_builds() {
        assert_eq!(describe_build(7_601), "Windows 7");
        assert_eq!(describe_build(9_200), "Windows 8 / 8.1");
        assert_eq!(describe_build(10_240), "Windows 10");
        assert_eq!(describe_build(26_300), "Windows 11 or newer");
    }

    #[test]
    fn parses_stored_config_file() {
        let stored = parse_stored_config(
            "# comment\napi_key=sk-test\nbase_url=http://127.0.0.1:1234/v1\nmodel=\"my-model\"\nworkspace=C:\\work\nunknown=1\n",
        );
        assert_eq!(stored.api_key.as_deref(), Some("sk-test"));
        assert_eq!(stored.base_url.as_deref(), Some("http://127.0.0.1:1234/v1"));
        assert_eq!(stored.model.as_deref(), Some("my-model"));
        assert_eq!(stored.workspace.as_deref(), Some("C:\\work"));
    }
}
