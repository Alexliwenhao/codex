# codex-win7-lite

A small, self-contained Codex-style coding agent that **actually runs on
Windows 7 SP1 (x64)**.

## Why a separate crate?

The main `codex-rs` workspace requires Rust 1.99 / `edition = "2024"`, and the
Rust standard library has required Windows 10 since Rust 1.78. No build made
with the current toolchain can start on Windows 7, regardless of runtime
fallbacks. `codex-win7-lite` is therefore a standalone crate (outside the
`codex-rs` workspace) that is compiled with **Rust 1.70**, whose standard
library still supports Windows 7 SP1, and depends only on `std`, `serde_json`
and WinHTTP (built into Windows 7).

The compatibility work in the main workspace (`codex-utils-windows-version`
and the ConPTY / VT / sandbox / code-mode fallbacks documented in
`docs/win7.md`) remains useful for a future Win7-capable build of the full
CLI; this crate provides an immediately usable Win7-native agent today.

## Features

- **`codex-win7-gui.exe` — native Win32 window GUI** (no console window):
  chat history, multi-line task input, Send / New chat buttons, and fields
  for API Key, model, endpoint URL and workspace directory. `Ctrl+Enter`
  sends, `Enter` inserts a newline. Settings are saved on Send to
  `%USERPROFILE%\.codex-lite\config.ini`. Implemented with hand-written
  `user32` / `gdi32` / `kernel32` FFI only (Windows 7-compatible APIs, no
  WebView/Electron/.NET). This is a lightweight native interface written for
  Windows 7 — it is **not** the ChatGPT / Codex Desktop app UI (which is a
  Microsoft Store app requiring Windows 10+ and is not part of this
  repository).
- `codex-win7-lite exec [OPTIONS] <PROMPT>...` — one-shot agent run.
- `codex-win7-lite` — interactive REPL (`/help`, `/clear`, `/exit`).
- `codex-win7-lite doctor` — reports Windows build, ConPTY/VT/sandbox
  availability, ANSI terminal readiness and endpoint configuration.
- Chat Completions API against any OpenAI-compatible endpoint over
  HTTP/HTTPS via WinHTTP (TLS 1.2 on Windows 7 requires the usual Windows 7
  SP1 updates / registry enablement).
- A `shell` tool that runs `cmd.exe /D /C <command>` in the workspace directory
  (120 s timeout, 16 KiB output cap per stream) and feeds exit code,
  stdout and stderr back to the model.
- No sandbox: commands run with the current user's privileges. Use it only in
  environments you trust (same limitation as the full CLI's Win7 fallback).

The CLI and the GUI share the same agent core in `src/lib.rs` (`Config`,
`run_turn_with`, `shell` tool, WinHTTP client). `src/main.rs` is the CLI
front end; `src/bin/codex-win7-gui/` is the GUI front end (UI thread owns all
HWNDs, a worker thread runs one model turn and posts events back with
`PostMessageW`).

## Build

Requirements: Rust 1.70.0 toolchain (`rustup toolchain install 1.70.0-x86_64-pc-windows-msvc`)
and a Visual Studio / Build Tools linker for the MSVC target.

```bat
cd win7-lite
build.cmd
```

or manually:

```powershell
$env:RUSTUP_TOOLCHAIN = '1.70.0-x86_64-pc-windows-msvc'
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --manifest-path win7-lite\Cargo.toml
```

The release profile uses `crt-static` so the executables do not require the
Visual C++ runtime redistributable on Windows 7. The build produces two
binaries:

- `target\release\codex-win7-lite.exe` — console CLI (PE subsystem 3).
- `target\release\codex-win7-gui.exe` — native window GUI (PE subsystem 2,
  `windows_subsystem = "windows"`).

Both report `OSVersion 6.0` / `SubsystemVersion 6.0` (Windows Vista/7
compatible) and their import tables contain only DLLs that ship with
Windows 7 SP1. The CLI imports `WINHTTP.dll`, `ntdll.dll`, `KERNEL32.dll`,
`ADVAPI32.dll`, `bcrypt.dll`; the GUI additionally imports `USER32.dll` and
`GDI32.dll`. There are no `vcruntime*`, UCRT, `WebView2Loader`, `api-ms-win-*`
or other Windows 10-only imports.

Copy `target\release\codex-win7-lite.exe` and `codex-win7-gui.exe` to the
Windows 7 machine (or run `scripts\install\install-win7.ps1 -CodexExe ...`,
which also installs a sibling `codex-win7-gui.exe` and creates shortcuts).

## Configuration

The GUI saves its fields to `%USERPROFILE%\.codex-lite\config.ini`
(`api_key`, `base_url`, `model`, `workspace`) whenever a task is sent. Both
front ends load that file first and then apply environment variables (which
take precedence over the file):

| Variable | Fallback | Default |
| --- | --- | --- |
| `CODEX_LITE_API_KEY` | `OPENAI_API_KEY` | empty (for local/no-auth servers) |
| `CODEX_LITE_BASE_URL` | `OPENAI_BASE_URL` | `https://api.openai.com/v1` |
| `CODEX_LITE_MODEL` | `OPENAI_MODEL` | `gpt-4o-mini` |
| `CODEX_LITE_MAX_TURNS` | — | `12` |

Example on Windows 7 (cmd.exe):

```bat
set OPENAI_API_KEY=sk-...
codex-win7-lite.exe doctor
codex-win7-lite.exe exec "List the files in this directory and summarize the README."
```

For a local OpenAI-compatible server without TLS:

```bat
set OPENAI_BASE_URL=http://192.168.1.10:1234/v1
set OPENAI_API_KEY=
codex-win7-lite.exe exec "Explain main.rs"
```

## Using the GUI on Windows 7

1. Run `install.cmd` from the package (it installs `codex.exe` and
   `codex-win7-gui.exe`, adds the folder to PATH and creates
   `Codex Win7 GUI` shortcuts on the Desktop and Start Menu), or run
   `codex-win7-gui.exe` directly from the extracted folder (no installation
   required).
2. In the window fill in **API Key** (masked), **模型** (model),
   **接口地址** (base URL, e.g. `https://api.openai.com/v1` or
   `http://192.168.1.10:1234/v1`) and **工作目录** (workspace folder for the
   `shell` tool), then type a task in the bottom box.
3. Click **发送 (Ctrl+Enter)** or press `Ctrl+Enter` in the input box;
   `Enter` inserts a newline. The chat pane shows your prompt, each `[命令]`
   executed through `cmd.exe`, its `[输出]` (exit code, stdout, stderr) and
   the final `Codex:` answer. ANSI escape sequences are stripped for display.
4. **新对话** clears the conversation history (the settings are kept).
   While a request is in progress both buttons are disabled; you can keep
   typing, but only one turn runs at a time.

## Verification performed

On a Windows 10 development machine (the binaries target Windows 7):

- Built with `RUSTUP_TOOLCHAIN=1.70.0` and
  `RUSTFLAGS=-C target-feature=+crt-static` (exit 0, no warnings).
- `cargo test --offline`: **10 passed, 0 failed**
  (`src/lib.rs` + `src/winhttp.rs`; the GUI binary has no unit tests).
- PE header (both binaries): machine `0x8664`, optional-header magic
  `0x020B`, OS version `6.0`, subsystem version `6.0`; no `vcruntime`
  dependency. `codex-win7-gui.exe` has PE subsystem `2` (Windows GUI) and
  imports `USER32.dll`, `GDI32.dll`, `KERNEL32.dll`, `WINHTTP.dll`,
  `ntdll.dll`, `ADVAPI32.dll`, `bcrypt.dll`.
- GUI smoke test on Windows 10 against the local mock server (driven via
  Win32 messages): the main window and all controls are created with the
  configured values; clicking **发送** appended the prompt, ran
  `echo hello-from-win7-lite` through the `shell` tool, displayed
  `[命令] ...`, `[输出] exit_code: 0 ... hello-from-win7-lite` and the final
  `Codex: TOOL_OK: ...` with ANSI codes stripped; the buttons were disabled
  while the worker ran and re-enabled afterwards; the fields were saved to
  `%USERPROFILE%\.codex-lite\config.ini`; a failing command showed
  `exit_code: 3` and `err-line`; an unreachable endpoint showed
  `[错误] WinHttpSendRequest failed: ... (os error 12029)` in the chat; **新对话**
  reset the transcript and a new turn after the reset worked; `Ctrl+Enter`
  sent the prompt (verified with real keyboard input). A screenshot was
  inspected to confirm the layout, fonts and Chinese labels render correctly.
  Note: `API Key` is a password edit, so reading it back via
  `WM_GETTEXT` from another process returns empty by design.
- `codex-win7-lite.exe doctor` prints `Windows build: 26300 (Windows 11 or newer)`
  and the expected ConPTY/VT/sandbox flags.
- `codex-win7-lite.exe exec "run the echo test"` against a local mock
  Chat Completions server returned `exit=0` and printed
  `TOOL_OK: exit_code: 0 | stdout: | hello-from-win7-lite | stderr:`,
  demonstrating the full HTTP → tool call → `cmd.exe` → tool result → final
  answer loop.
- A failing shell command (`echo out-line & echo err-line 1>&2 & exit /b 3`)
  returned `exit=0` from the CLI and `TOOL_OK: exit_code: 3 | stdout: | out-line | stderr: | err-line`
  from the mock, proving exit codes and stderr are fed back to the model.
- The interactive REPL (`run the echo test`, then `/exit`) printed the banner,
  executed the tool and exited with code 0.
- HTTPS/TLS over WinHTTP against the real `https://api.openai.com/v1/chat/completions`
  endpoint with an invalid key returned `exit=1` and
  `API request to https://api.openai.com/v1/chat/completions failed with HTTP 401: ... invalid_api_key`,
  proving the TLS handshake, request formatting and HTTP error reporting work
  (no real API key was used).
- Import table parsed from the PE: `WINHTTP.dll`, `ntdll.dll`,
  `KERNEL32.dll`, `ADVAPI32.dll`, `bcrypt.dll` only.

It has **not** been run on a real Windows 7 machine in this environment; see
`docs/win7.md` for remaining caveats (TLS 1.2 enablement, conhost plain-text
output, etc.). The GUI deliberately uses only APIs available on Windows 7 SP1
(`CreateWindowExW`, `SetWindowLongPtrW`, `SendMessageW`, `PostMessageW`,
`CreateFontW`, `SetProcessDPIAware`, ...), and `SetWindowLongPtrW` is the
64-bit entry point needed by the x64 build.

### Why not the ChatGPT / Codex Desktop UI?

The native ChatGPT / Codex Desktop experience (`codex app`) is a separate
Microsoft Store application (`OpenAI.Codex_*` package). Its source is not in
this repository (the repo contains the CLI, the terminal TUI in
`codex-rs/tui`, and `app-server`), its installer is a Microsoft Store
package that requires Windows 10 or newer, and `codex app` explicitly refuses
to run on Windows 8 or older
(`codex-rs/cli/src/desktop_app/windows.rs`:
"The Codex Desktop app requires Windows 10 or newer and is not available on
Windows 7"). It also cannot be rebuilt from this repository. The Win32 GUI
in `codex-win7-gui.exe` is therefore a small native window written
specifically for Windows 7 that talks to the same Chat Completions API as
the CLI, not a port of the Store app.
