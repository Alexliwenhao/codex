//! codex-win7-lite: a minimal, self-contained coding agent that can run on
//! Windows 7 SP1 (x64). This binary is the command-line front end; the shared
//! agent core lives in `lib.rs` and is also used by `codex-win7-gui.exe`.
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
//! Configuration is loaded by `Config::from_env` (see `lib.rs`):
//!   %USERPROFILE%\.codex-lite\config.ini (written by the GUI), then
//!   CODEX_LITE_API_KEY  or OPENAI_API_KEY   bearer token (may be empty for local servers)
//!   CODEX_LITE_BASE_URL or OPENAI_BASE_URL  default https://api.openai.com/v1
//!   CODEX_LITE_MODEL    or OPENAI_MODEL     default gpt-4o-mini
//!   CODEX_LITE_MAX_TURNS                    default 12

use codex_win7_lite::ansi_wrapper_present;
use codex_win7_lite::describe_build;
use codex_win7_lite::run_turn;
use codex_win7_lite::system_message;
use codex_win7_lite::windows_build_number;
use codex_win7_lite::yes_no;
use codex_win7_lite::Config;
use codex_win7_lite::DEFAULT_BASE_URL;
use codex_win7_lite::DEFAULT_MODEL;
use codex_win7_lite::VERSION;
use std::env;
use std::io::BufRead;
use std::io::Write;
use std::path::PathBuf;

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
    if !conemu && !ansicon && ansi_wrapper_present() {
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
