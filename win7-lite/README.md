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

The release profile uses `crt-static` so the executable does not require the
Visual C++ runtime redistributable on Windows 7. The produced PE header
reports `SubsystemVersion 6.0` (Windows Vista/7 compatible) and its import
table contains only DLLs that ship with Windows 7 SP1:
`WINHTTP.dll`, `ntdll.dll`, `KERNEL32.dll`, `ADVAPI32.dll`, `bcrypt.dll`.
There are no `vcruntime*`, UCRT or `api-ms-win-*` imports.

Copy `target\release\codex-win7-lite.exe` to the Windows 7 machine (for
example with `scripts\install\install-win7.ps1 -CodexExe ...`).

## Configuration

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

## Verification performed

On a Windows 10 development machine (the binary targets Windows 7):

- Built with `RUSTUP_TOOLCHAIN=1.70.0` and
  `RUSTFLAGS=-C target-feature=+crt-static` (exit 0, no warnings).
- PE header: machine `0x8664`, optional-header magic `0x020B`, OS version
  `6.0`, subsystem version `6.0`; no `vcruntime` dependency.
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
output, etc.).
