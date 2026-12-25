//! codex-win7-lite: a minimal, self-contained coding agent that can run on
//! Windows 7 SP1 (x64).
//!
//! Why this exists: the main Codex workspace needs Rust 1.99 / edition 2024,
//! and Rust's standard library has required Windows 10 since Rust 1.78, so
//! the full Codex CLI cannot be built for Windows 7 today. This small crate is
//! compiled with Rust 1.70 (whose std still supports Windows 7 SP1) and uses
//! only `std` + `serde_json` + WinHTTP (built into Windows 7) to provide a
//! usable non-interactive/REPL agent:
//!
//!   * Chat Completions API against any OpenAI-compatible endpoint
//!     (OpenAI, Azure-compatible gateways, local Ollama/LM Studio, ...).
//!   * A `shell` tool that runs `cmd.exe /D /C <command>` in the workspace
//!     directory and feeds stdout/stderr/exit code back to the model.
//!   * A `doctor` command that reports Windows version / ANSI terminal
//!     readiness on Windows 7.
//!
//! Configuration (environment variables):
//!   CODEX_LITE_API_KEY  or OPENAI_API_KEY   bearer token (may be empty for local servers)
//!   CODEX_LITE_BASE_URL or OPENAI_BASE_URL  default https://api.openai.com/v1
//!   CODEX_LITE_MODEL    or OPENAI_MODEL     default gpt-4o-mini

mod winhttp;

use serde_json::json;
use serde_json::Value;
use std::env;
use std::io::BufRead;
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

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
const DEFAULT_MODEL: &str = "gpt-4o-mini";
const MAX_TOOL_OUTPUT_CHARS: usize = 16 * 1024;
const SHELL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone)]
struct Config {
    api_key: String,
    base_url: String,
    model: String,
    max_turns: usize,
    cwd: PathBuf,
}

impl Config {
    fn from_env() -> Self {
        let api_key = env::var("CODEX_LITE_API_KEY")
            .or_else(|_| env::var("OPENAI_API_KEY"))
            .unwrap_or_default();
        let base_url = env::var("CODEX_LITE_BASE_URL")
            .or_else(|_| env::var("OPENAI_BASE_URL"))
            .unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        let model = env::var("CODEX_LITE_MODEL")
            .or_else(|_| env::var("OPENAI_MODEL"))
            .unwrap_or_else(|_| DEFAULT_MODEL.to_string());
        let max_turns = env::var("CODEX_LITE_MAX_TURNS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(12);
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Config {
            api_key,
            base_url,
            model,
            max_turns,
            cwd,
        }
    }

    fn chat_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    std::process::exit(real_main(&args));
}

fn real_main(args: &[String]) -> i32 {
    if args.is_empty() {
        return run_interactive();
    }
    match args[0].as_str() {
        "-h" | "--help" | "help" => {
            print_help();
            0
        }
        "-V" | "--version" | "version" => {
            println!("codex-win7-lite {VERSION}");
            0
        }
        "doctor" => run_doctor(),
        "exec" => run_exec(&args[1..]),
        other => {
            eprintln!("error: unknown command `{other}`");
            eprintln!("Run `codex-win7-lite --help` for usage.");
            2
        }
    }
}

fn print_help() {
    println!("codex-win7-lite {VERSION} - Codex-style coding agent for Windows 7");
    println!();
    println!("USAGE:");
    println!("  codex-win7-lite exec [OPTIONS] <PROMPT>...   Run one agent task and exit");
    println!("  codex-win7-lite                              Start an interactive prompt");
    println!(
        "  codex-win7-lite doctor                       Check Windows 7 environment readiness"
    );
    println!("  codex-win7-lite --version                    Print version");
    println!();
    println!("EXEC OPTIONS:");
    println!("  -m, --model <MODEL>      Override the model (default: $CODEX_LITE_MODEL or {DEFAULT_MODEL})");
    println!("  -C, --cwd <DIR>          Workspace directory for shell commands (default: current directory)");
    println!("      --max-turns <N>      Maximum model turns per prompt (default: 12)");
    println!();
    println!("ENVIRONMENT:");
    println!("  CODEX_LITE_API_KEY / OPENAI_API_KEY    API key (may be empty for local servers)");
    println!("  CODEX_LITE_BASE_URL / OPENAI_BASE_URL  API base URL (default: {DEFAULT_BASE_URL})");
    println!("  CODEX_LITE_MODEL / OPENAI_MODEL        Model name (default: {DEFAULT_MODEL})");
    println!("  CODEX_LITE_MAX_TURNS                   Maximum model turns (default: 12)");
    println!();
    println!("Interactive commands: /help, /clear, /exit");
}

fn run_exec(args: &[String]) -> i32 {
    let mut config = Config::from_env();
    let mut prompt_parts: Vec<String> = Vec::new();
    let mut end_of_flags = false;
    let mut index = 0;

    while index < args.len() {
        let arg = args[index].as_str();
        if end_of_flags {
            prompt_parts.push(arg.to_string());
            index += 1;
            continue;
        }
        match arg {
            "--" => end_of_flags = true,
            "-h" | "--help" => {
                print_help();
                return 0;
            }
            "-m" | "--model" => {
                index += 1;
                if index >= args.len() {
                    eprintln!("error: {arg} requires a value");
                    return 2;
                }
                config.model = args[index].clone();
            }
            "-C" | "--cwd" => {
                index += 1;
                if index >= args.len() {
                    eprintln!("error: {arg} requires a value");
                    return 2;
                }
                config.cwd = PathBuf::from(&args[index]);
            }
            "--max-turns" => {
                index += 1;
                if index >= args.len() {
                    eprintln!("error: --max-turns requires a value");
                    return 2;
                }
                match args[index].parse::<usize>() {
                    Ok(value) if value > 0 => config.max_turns = value,
                    _ => {
                        eprintln!("error: --max-turns expects a positive integer");
                        return 2;
                    }
                }
            }
            other => prompt_parts.push(other.to_string()),
        }
        index += 1;
    }

    let prompt = prompt_parts.join(" ");
    if prompt.trim().is_empty() {
        eprintln!("error: missing prompt. Usage: codex-win7-lite exec [OPTIONS] <PROMPT>...");
        return 2;
    }
    if !config.cwd.is_dir() {
        eprintln!(
            "error: workspace directory does not exist: {}",
            config.cwd.display()
        );
        return 2;
    }

    let mut messages = vec![system_message(&config.cwd)];
    match run_turn(&config, &mut messages, &prompt) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

fn run_interactive() -> i32 {
    let config = Config::from_env();
    if !config.cwd.is_dir() {
        eprintln!(
            "error: workspace directory does not exist: {}",
            config.cwd.display()
        );
        return 2;
    }

    println!("codex-win7-lite {VERSION} (Windows 7 compatible agent)");
    println!("Workspace: {}", config.cwd.display());
    println!("Model: {}  Endpoint: {}", config.model, config.chat_url());
    if config.api_key.is_empty() {
        println!("API key: (not set; only local/no-auth endpoints will work)");
    }
    println!("Type a prompt, or /help, /clear, /exit.");

    let stdin = std::io::stdin();
    let mut messages = vec![system_message(&config.cwd)];

    loop {
        print!("codex> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                eprintln!("error reading input: {error}");
                return 1;
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match trimmed {
            "/exit" | "/quit" => break,
            "/help" => {
                println!("Commands: /help, /clear (reset conversation), /exit");
                println!("Prefix a prompt with nothing special; it is sent to the model as-is.");
                continue;
            }
            "/clear" => {
                messages.truncate(1);
                println!("conversation cleared");
                continue;
            }
            _ => {}
        }
        if let Err(error) = run_turn(&config, &mut messages, trimmed) {
            eprintln!("error: {error}");
        }
    }
    0
}

fn system_message(cwd: &Path) -> Value {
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

fn run_turn(config: &Config, messages: &mut Vec<Value>, prompt: &str) -> Result<(), String> {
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
            // Windows 7 conhost.exe does not interpret ANSI/VT escape codes, so
            // strip them unless an ANSI-capable wrapper (ConEmu/ANSICON) is active.
            if ansi_wrapper_present() {
                println!("{trimmed_content}");
            } else {
                println!("{}", strip_ansi(trimmed_content));
            }
            let _ = std::io::stdout().flush();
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
                        eprintln!("$ {command}");
                        run_shell(&command, &config.cwd)
                    }
                    Err(error) => format!("error: {error}"),
                }
            } else {
                format!("error: unknown tool `{name}` (only `shell` is available)")
            };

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
fn run_shell(command: &str, cwd: &Path) -> String {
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

fn ansi_wrapper_present() -> bool {
    env::var("ConEmuANSI")
        .map(|value| value.eq_ignore_ascii_case("ON"))
        .unwrap_or(false)
        || env::var_os("ANSICON").is_some()
}

/// Remove ANSI/VT escape sequences (CSI, OSC and two-byte escapes) so output
/// stays readable in Windows 7's conhost.exe, which has no VT processing.
fn strip_ansi(input: &str) -> String {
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

fn truncate(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n...[truncated]", &value[..end])
}

fn run_doctor() -> i32 {
    println!("codex-win7-lite {VERSION} doctor");
    match windows_build_number() {
        Some(build) => {
            println!("Windows build: {build} ({})", describe_build(build));
            println!(
                "  ConPTY (Windows 10 1809+, build 17763+): {}",
                yes_no(build >= 17_763)
            );
            println!(
                "  VT console processing (Windows 10 1511+, build 10586+): {}",
                yes_no(build >= 10_586)
            );
            println!(
                "  Codex Windows sandbox (Windows 10+): {}",
                yes_no(build >= 10_240)
            );
            if build < 10_240 {
                println!("  Codex branch feature checks on this host:");
                println!("    - codex-utils-pty falls back to pipe-based spawn (no ConPTY)");
                println!("    - Windows sandbox is disabled with a warning");
                println!("    - code-mode / Desktop app are unavailable");
            }
        }
        None => println!("Windows build: unknown (RtlGetVersion unavailable)"),
    }

    let conemu = env::var("ConEmuANSI")
        .map(|value| value.eq_ignore_ascii_case("ON"))
        .unwrap_or(false);
    let ansicon = env::var_os("ANSICON").is_some();
    println!(
        "ANSI terminal wrapper: {} (ConEmuANSI=ON: {}, ANSICON: {})",
        yes_no(conemu || ansicon),
        yes_no(conemu),
        yes_no(ansicon)
    );
    if !conemu && !ansicon {
        println!("  Note: the full Codex TUI needs ConEmu or ANSICON on Windows 7;");
        println!("        codex-win7-lite only prints plain text and works in conhost.");
    }

    let config = Config::from_env();
    println!("Endpoint: {}", config.chat_url());
    println!("Model: {}", config.model);
    println!(
        "API key: {}",
        if config.api_key.is_empty() {
            "not set (local/no-auth servers only)"
        } else {
            "set"
        }
    );
    println!("Workspace: {}", config.cwd.display());
    println!(
        "Rust std Windows 7 support: this binary is built with Rust 1.70 (Win7-capable toolchain)."
    );
    0
}

fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

fn describe_build(build: u32) -> &'static str {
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
fn windows_build_number() -> Option<u32> {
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
fn windows_build_number() -> Option<u32> {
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
        assert_eq!(parse_shell_arguments(r#"{"cmd":"echo hi"}"#).unwrap(), "echo hi");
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
            message_content_text(Some(&json!([{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]))),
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
}
