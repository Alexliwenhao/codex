# Windows 7 support (experimental)

This branch (`feat/win7-support`) adds a runtime compatibility layer so Codex
degrades gracefully on Windows 7 (and Windows 8/8.1) instead of panicking on
APIs that only exist on Windows 10+.

> **Important limitation — please read first**
>
> The upstream Codex toolchain (`rust-toolchain.toml` pins Rust 1.99.1,
> `edition = "2024"`) and several of its dependencies (V8 152, WinRT/Appx
> sandbox packages, `windows-sys` API sets) cannot produce a native Windows 7
> executable today: Rust's standard library has required Windows 10 since
> Rust 1.78. The changes on this branch make Codex **detect the OS version
> and fall back to Windows 7-compatible code paths**; they are a prerequisite
> for a dedicated low-toolchain build (Rust <= 1.77) or a Win7 lite edition.
> See `WIN7_PORTING_ANALYSIS.md` at the repository root for the complete
> feasibility analysis, external evidence, and phased roadmap.

## What changes on Windows 7 / 8 / 8.1

| Area | Upstream behaviour | Windows 7 behaviour on this branch |
| --- | --- | --- |
| OS detection | Ad-hoc build checks in individual crates | Shared `codex-utils-windows-version` crate using `ntdll!RtlGetVersion` (works on every Windows version; not affected by manifest-based version lies) |
| Pseudo console (ConPTY) | `lazy_static! CONPTY = ... .expect("this system does not support conpty...")` — panics during PTY load | Lazy `OnceLock`, no panic. `PsuedoCon::new`/`resize` return a descriptive error if a PTY is still requested |
| Interactive shell spawn | Always goes through `portable-pty`/ConPTY when `tty = true` | `codex-utils-pty` and `codex-sandboxing` fall back to pipe-based spawn (`stdin` + stdout/stderr pipes) so commands and the agent loop still run |
| TUI console mode | `SetConsoleMode(ENABLE_VIRTUAL_TERMINAL_PROCESSING)` fails with `ERROR_INVALID_PARAMETER` | If `ConEmuANSI=ON` or `ANSICON` is set, the TUI proceeds (those terminals translate escapes themselves); otherwise it exits with an actionable message suggesting ConEmu/ANSICON or `codex exec` |
| Windows sandbox (elevated/unelevated/MXC) | Assumes Appx/WinRT package identity and packaged service (Windows 10+) | `prepare_windows_sandbox_config` emits a warning and disables sandboxing; `SandboxManager` returns `SandboxType::None`; `codex sandbox setup` fails with a clear message |
| Code mode (V8-backed host) | Starts `code-mode-host` (V8 152) | `ProcessOwnedGrpcCodeModeSessionProvider::availability()` reports code mode unsupported; the rest of Codex runs |
| Unix-domain socket peer check | `WSAIoctl(SIO_AF_UNIX_GETPEERPID)` (Windows 10 17063+) | Skipped on Windows 8.1 and older; the `uds_windows` crate uses named pipes there |
| Desktop app install helper | Opens the Microsoft Store installer | Fails with a clear message that the Desktop app needs Windows 10+ |

All checks are based on the real OS build (`RtlGetVersion`), so a binary
running on Windows 10/11 keeps the upstream behaviour.

## Building on Windows 7

The current workspace cannot be compiled with a Windows 7-capable Rust
toolchain (`rustc <= 1.77`, no `edition = "2024"`). The compatibility layer
compiles with the regular modern toolchain and is unit-tested on Windows 10+.
For a single-machine Windows 7 deployment, follow the phased plan in
`WIN7_PORTING_ANALYSIS.md` (section 5, option B):

1. Back-port the `codex-utils-windows-version` checks and fallbacks from this
   branch onto a Rust <= 1.77 baseline, or
2. Use the standalone **`win7-lite/`** crate included on this branch: a
   Rust 1.70 (Win7-capable toolchain), `std` + WinHTTP coding agent that
   provides a **native Win32 window GUI** (`codex-win7-gui.exe`), plus the
   `codex-win7-lite exec` / interactive REPL / `doctor` CLI, with a `shell`
   tool (`cmd.exe /D /C`) over any OpenAI-compatible Chat Completions
   endpoint. See `win7-lite/README.md`.

```powershell
# Build with the Win7-capable Rust 1.70 toolchain (static CRT):
cd win7-lite
.\build.cmd
# -> win7-lite\target\release\codex-win7-gui.exe (PE subsystem 2 = GUI)
# -> win7-lite\target\release\codex-win7-lite.exe (PE subsystem 3 = console)

# On Windows 7:
codex-win7-gui.exe                 # window UI: chat history, input, Send/New chat,
                                   # API Key / model / URL / workspace fields
codex-win7-lite.exe doctor
set OPENAI_API_KEY=sk-...
codex-win7-lite.exe exec "List the files and summarize this repository."
```

The lite binaries were built successfully with Rust 1.70.0 and exercised on
Windows 10 against:

- a mock Chat Completions server: HTTP request -> `shell` tool call ->
  `cmd.exe` execution -> tool result -> final answer (`exit=0`,
  `TOOL_OK: exit_code: 0 | stdout: | hello-from-win7-lite | stderr:`);
- a failing `shell` command: exit code 3 and stderr were reported back to the
  model (`TOOL_OK: exit_code: 3 | stdout: | out-line | stderr: | err-line`);
- the interactive REPL (`run the echo test`, `/exit`), exit code 0;
- the native GUI (`codex-win7-gui.exe`), driven through Win32 messages: the
  window and controls are created, Send/Ctrl+Enter run a turn, `[命令]` /
  `[输出]` / `Codex:` lines with ANSI stripped are appended, buttons are
  disabled while busy, fields are saved to `~\.codex-lite\config.ini`, a
  failing command shows `exit_code: 3` + stderr, an unreachable endpoint
  shows `[错误] WinHttpSendRequest failed ... (os error 12029)`, and New chat
  resets the transcript;
- the real `https://api.openai.com/v1/chat/completions` endpoint with an
  invalid key: the request reached OpenAI over TLS and returned HTTP 401 with
  the API's JSON error body (proving WinHTTP HTTPS works; no valid key was
  available for a full live completion).

PE inspection: both binaries report `OSVersion=6.0`, `SubsystemVersion=6.0`.
Imports of the CLI: only `WINHTTP.dll`, `ntdll.dll`, `KERNEL32.dll`,
`ADVAPI32.dll`, `bcrypt.dll`; the GUI additionally imports `USER32.dll` and
`GDI32.dll` (all present on Windows 7 SP1; no WebView2/Electron/.NET). They
have not yet been run on a real Windows 7 host; enable TLS 1.2 for HTTPS
endpoints on Windows 7 SP1 as usual.

The GUI is a small Win32 window written for Windows 7, **not** the ChatGPT /
Codex Desktop app (that app is a separate Microsoft Store package whose
source is not in this repository, and `codex app` refuses to run on
Windows 8 or older).

## Installing on Windows 7

`scripts/install/install.ps1` uses `[System.Runtime.InteropServices.RuntimeInformation]`
and other PowerShell 5+/Windows 10 APIs, so it cannot run on Windows 7's
PowerShell 2.0. Use the compatibility wrapper instead:

```powershell
# PowerShell 2.0 compatible. Place a Win7-capable build (for example
# win7-lite\target\release\codex-win7-lite.exe) somewhere on the Win7 machine
# or pass -CodexExe, then run from Windows 7:
powershell -ExecutionPolicy Bypass -File scripts\install\install-win7.ps1 -CodexExe .\codex-win7-lite.exe
```

The script copies the executable to `%LOCALAPPDATA%\Programs\codex\bin`
(as `codex.exe`), adds that directory to the user `PATH`, verifies that the
binary can start, and prints the environment variables needed for an
ANSI-capable terminal (ConEmu/ANSICON) on Windows 7. If `codex-win7-gui.exe`
is passed with `-GuiExe` (or sits next to `-CodexExe`, as in the release
zip), it is installed alongside as `codex-win7-gui.exe` and `Codex Win7 GUI`
shortcuts are created on the Desktop and Start Menu (disable with
`-NoShortcuts`).

## Verifying the compatibility layer

```powershell
# Pure predicate and runtime tests (works on any Windows version; the runtime
# test compares RtlGetVersion's build against the pure predicates):
cargo test --manifest-path codex-rs\Cargo.toml -p codex-utils-windows-version

# Check that the affected crates still compile on modern Windows:
cargo check --manifest-path codex-rs\Cargo.toml `
  -p codex-utils-windows-version -p codex-utils-pty -p codex-sandboxing `
  -p codex-uds -p codex-core -p codex-tui -p codex-cli
```

Because this development machine runs Windows 10 (build 26300), the fallback
branches are covered by unit tests over synthetic build numbers
(`build_is_windows_7`, `build_supports_conpty`,
`build_supports_virtual_terminal_processing`,
`build_supports_windows_sandbox`), not by an actual Windows 7 host.

### Verification status on this branch

Run on Windows 10 build 26300 with the repository's pinned Rust 1.99.1
(`cargo ... --offline --locked`):

| Command | Result |
| --- | --- |
| `cargo test -p codex-utils-windows-version` | **5 passed, 0 failed** (includes `runtime_helpers_agree_with_detected_build`) |
| `cargo check -p codex-utils-pty -p codex-uds -p codex-sandboxing` | **exit 0** |
| `cargo check -p codex-core` | **exit 0** |
| `cargo check -p codex-tui` | **exit 0** |
| `cargo check -p codex-cli` | **exit 0** |

Notes:

- `cargo check -p codex-core` needs Rust 1.99.1: `codex-feedback` uses
  `VecDeque::retain_back`, which is unavailable on older toolchains (e.g.
  1.96.0).
- Workspace verification requires the `runfiles` and `mxc-sdk` git
  dependencies; `cargo fetch --locked` was run once beforehand.
- `win7-lite` was built with Rust 1.70.0 and its 10 unit tests pass; the
  CLI and the native Win32 GUI were exercised against the mock server and a
  real HTTPS endpoint on Windows 10 (see `win7-lite/README.md`).
- **Not yet verified on an actual Windows 7 SP1 x64 host/VM** — the
  development machine has no Windows 7 image available and Hyper-V management
  requires elevation not available here.

## Known limitations on Windows 7

- Codex requires a Windows 10+ build artifact until the phased lite build is
  produced; this branch only guarantees graceful degradation where such a
  binary runs.
- No sandbox is available; treat any Win7 deployment as trusted-environment-only.
- The TUI needs ConEmu or ANSICON because `conhost.exe` on Windows 7 does not
  parse ANSI/VT sequences; `codex exec` works without them.
- Code mode, the Desktop app, and MCP servers built on modern runtimes are
  unavailable.
- Python on Windows 7 caps at 3.8.10 (not 3.18); see `WIN7_PORTING_ANALYSIS.md`
  section 6 for details.
