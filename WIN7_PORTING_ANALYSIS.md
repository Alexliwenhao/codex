# Codex CLI 迁移到 Windows 7 的可行性分析与改造方案

> 分析对象：`openai/codex` 当前 `main` 快照（commit `e5704dc1`，"Keep MCP executor stdio open after recoverable oversized replies (#70628)"）
> 仓库路径：`D:\myProject\codex`
> 分析日期：2026-12-25
> 说明：本文是基于仓库源码/配置 + 官方发布说明的静态分析，未在真实 Windows 7 机器上实际运行二进制。文中所有仓库结论均标注文件路径与行号；外部版本事实标注来源 URL 与原文。

---

## 0. 一句话结论

**当前 Codex CLI 不可能直接在 Windows 7 上运行；官方文档已经把支持范围写成“Windows 11 via WSL2”。** 阻碍不是单一补丁能解决的，而是工具链（Rust 1.99.1 + edition 2024，Rust 自 1.78 起 Windows 目标最低要求 Windows 10）、Win10 专属 Win32 API（ConPTY、VT console mode、Appx/WinRT 打包服务）、V8 152（Chromium 现代 V8，Win7 上 Chrome 止步 109）、微软商店桌面端等层层叠加。**若必须在 Win7 使用 Codex，推荐把 Codex 跑在 Win10+/Linux 远端（SSH 终端或远程 app-server），Win7 只做终端/瘦客户端；** 退而求其次是从历史版本裁剪一个 “codex-win7-lite” 分支（只保留非交互 `codex exec`/管道工具执行、去掉 ConPTY/TUI VT/沙箱/V8/桌面端），这是月级工程且需长期维护。VxKex/Extended Kernel 之类非官方 API 扩展层不推荐用于生产。

**关于 Python：Windows 7 能用的最高官方 Python 是 3.8.x，不是 3.18（历史上不存在 3.18 这个 Win7 可用的版本）。** 具体是 **Python 3.8.10**（2021-05-03 发布）为最后一个提供 Windows 安装包的版本；之后 3.8.11–3.8.20 只有源码安全更新，3.8 于 2024-10-07 EOL；Python 3.9.0 的安装器已明确拒绝安装在 Windows 7 上。**Codex Agent 本体（Rust 原生 exe）完全不依赖 Python**，Python 只与两种可选场景有关：Python SDK（`openai-codex` 要求 Python ≥ 3.10，无法装在 Win7 的 3.8 上）与外部 MCP server / hooks / skills 脚本（可选，可用 3.8 兼容写法或换非 Python 实现）。

---

## 1. 关键结论速览

| 问题 | 结论 | 关键依据 |
| --- | --- | --- |
| 官方支持 Win7 吗？ | 否。官方系统要求写的是 Windows 11 via WSL2 | `docs/install.md:7` |
| 用当前代码 + 当前工具链能编出 Win7 可用 exe 吗？ | 不能。Rust 1.99.1 / edition 2024；Rust 1.78 起 Windows 目标最低要求 Windows 10 | `codex-rs/rust-toolchain.toml:2`、`codex-rs/Cargo.toml:189`、Rust 1.78 发布说明 |
| 即使编出来，能启动吗？ | 大概率在 PTY/TUI 初始化就失败：ConPTY 需要 Win10 1809 (build 17763)+；TUI 需要 `ENABLE_VIRTUAL_TERMINAL_PROCESSING`（Win10 1511+） | `utils/pty/src/win/psuedocon.rs:66,90-112`、`tui/src/tui.rs:1978-2023`、`tui/src/tui/windows_console.rs:9` |
| Windows 沙箱能在 Win7 用吗？ | 不能，且默认就是关闭的；启用模式下依赖 Restricted Token、WFP、Appx/WinRT 打包服务（`WindowsSandboxLevel::{RestrictedToken,Elevated}`） | `protocol/src/config_types.rs:310-319`、`windows-sandbox-rs/`、`windows-sandbox-service/` |
| code-mode / V8 能在 Win7 用吗？ | 不能：`v8 = "=152.2.0"`，现代 Chromium V8 早已不支持 Win7（Chrome 109 是最后支持 Win7 的 Chrome） | `codex-rs/Cargo.toml:596`、`code-mode-runtime/Cargo.toml:33`、Chrome 109 / Node V8 对照 |
| 桌面端能在 Win7 用吗？ | 不能：`codex app` 下载的是 Microsoft Store 安装器（`get.microsoft.com/installer/download/...`） | `cli/src/desktop_app/windows.rs:6-7` |
| 非交互 shell 工具执行在 Win7 有希望吗？ | 有：非 TTY 路径走 pipe（不是 ConPTY）；`codex-rs/core/src/exec.rs` 用 `tokio::process::Command` 管道，`sandboxing/src/spawn.rs` 在 `!tty` 时走 pipe | `core/src/exec.rs`、`sandboxing/src/spawn.rs` |
| 安装脚本能在 Win7 跑吗？ | 默认不行：Win7 自带 PowerShell 2.0（无 `irm`）；脚本用 `RuntimeInformation.OSArchitecture`（需 .NET 4.7.1+）与 `tar -xzf`（Win10 1803+ 才自带 bsdtar） | `scripts/install/install.ps1:949,954,1112,1119` |
| npm 包装器能在 Win7 用吗？ | 不建议/基本不行：`codex-cli` 声明 `node >= 16`，而 Node.js 自 14.0.0 起移除 Win7 支持（14.5.0 部分回退；MSI 安装器仍拒绝 Win7） | `codex-cli/package.json`、`package.json`、Node.js 官方 issue #35430 |
| Agent 需要 Python 吗？ | 不需要。生产 Rust 代码中无 Python 依赖；grep 仅在测试/fixture/hook 测试里出现 `python` | 见第 6 节 grep 结果 |
| Win7 最高 Python 版本？ | **3.8.x（最后安装包 3.8.10）**，不是 3.18 | python.org 3.9.0 / 3.8.10 发布页 |

---

## 2. 仓库证据：当前 Codex 面向的平台

### 2.1 官方系统要求（直接写明 Win11 + WSL2）

`docs/install.md:7`：

```markdown
| Operating systems           | macOS 12+, Ubuntu 20.04+/Debian 10+, or Windows 11 **via WSL2** |
```

`README.md:22` 的 Windows 安装入口是 PowerShell 一行命令（`powershell -ExecutionPolicy ByPass -c "irm https://chatgpt.com/codex/install.ps1 | iex"`），或 `npm install -g @openai/codex`，或下载 GitHub Releases 二进制。

### 2.2 工具链与语言版本（Win7 构建的首个硬阻塞）

- `codex-rs/rust-toolchain.toml:2-3`：

```toml
channel = "1.99.1"
components = ["clippy", "rustfmt", "rust-src"]
```

- `codex-rs/Cargo.toml:189`：`edition = "2024"`（Edition 2024 要求 rustc ≥ 1.85）。
- 发布流水线 `.github/workflows/rust-release-windows.yml` 使用 `dtolnay/rust-toolchain` 的 `1.99.1`，矩阵目标只有两个：
  - `x86_64-pc-windows-msvc`
  - `aarch64-pc-windows-msvc`
  - 产物清单 `WINDOWS_BINARIES`：`codex codex-code-mode-host codex-exec-server codex-responses-api-proxy codex-windows-sandbox-setup codex-windows-sandbox-service codex-command-runner codex-app-server`。
  - 没有 32 位 Windows（`i686`）目标，也没有 Win7 专用目标。
- 开发环境脚本 `codex-rs/scripts/setup-windows.ps1:18,119,130,140`：
  - "Requires winget ... Most modern Windows 10/11 have it preinstalled."
  - `throw "winget is required. Please update to the latest Windows 10/11 or install winget."`
  - 安装的 SDK 组件为 `Microsoft.VisualStudio.Component.Windows11SDK.22000`。

外部官方确认（Rust 1.78 发布说明，2024-05-02）：
<https://blog.rust-lang.org/2024/05/02/Rust-1.78.0/>

> "As previously announced, Rust 1.78 has increased its minimum requirement to Windows 10 for the following targets:
> x86_64-pc-windows-msvc, i686-pc-windows-msvc, x86_64-pc-windows-gnu, i686-pc-windows-gnu, x86_64-pc-windows-gnullvm, i686-pc-windows-gnullvm"

即：本地仓使用 Rust `1.99.1`，官方标准库对这些 Windows 目标的最低要求已是 **Windows 10**；`1.78+` 的标准库不再支持 Win7。要用官方 Rust 编译 Win7 目标，只能退回 **rustc ≤ 1.77.x**（且无法编译 edition 2024 代码，详见第 5 节）。

### 2.3 ConPTY：Windows 7 上 PTY 路径直接不可用

`codex-rs/utils/pty/src/win/psuedocon.rs`：

- 第 66 行：`const MIN_CONPTY_BUILD: u32 = 17_763;`（17,763 = Windows 10 1809，即 October 2018 Update）。
- 第 90-96 行：

```rust
lazy_static! {
    static ref CONPTY: ConPtyFuncs = ConPtyFuncs::open(Path::new("kernel32.dll")).expect(
        "this system does not support conpty.  Windows 10 October 2018 or newer is required",
    );
    ...
}
```

- 第 98-112 行：`conpty_supported()` 通过 ntdll `RtlGetVersion` 读取 `dwBuildNumber` 并判断 `>= MIN_CONPTY_BUILD`。
- `codex-rs/utils/pty/src/pty.rs`：`platform_native_pty_system()` 在 Windows 下固定返回 `crate::win::ConPtySystem::default()`；`spawn_process_portable` 直接 `openpty`（即走 ConPTY）。`conpty_supported()` 仅被导出，**PTY 创建路径没有在 ConPTY 不可用时自动降级**。

也就是说：Win7 上 `CreatePseudoConsole` 导出函数不存在，`ConPtyFuncs::open(...).expect(...)` 会触发 panic/初始化失败。

### 2.4 TUI：依赖 VT 控制台模式（Win10 1511+）

`codex-rs/tui/src/tui.rs:1978-2023`：

```rust
fn ensure_virtual_terminal_processing() -> Result<()> {
    ...
    const ENABLE_PROCESSED_OUTPUT ... ENABLE_VIRTUAL_TERMINAL_PROCESSING ...
    let requested = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
    ...
    if unsafe { SetConsoleMode(handle, mode | requested) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
```

调用点：`tui.rs:263`、`:1732`、`:1897` 使用 `?` 传播错误（`:353`、`:1821`、`:1841`、`:1864` 也检查该错误）。Win7 自带 conhost 不支持 `ENABLE_VIRTUAL_TERMINAL_PROCESSING`，`SetConsoleMode` 会失败，TUI 无法按当前方式初始化。

辅助证据：
- `codex-rs/tui/src/tui/windows_console.rs:9`：`const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;`，并使用 `Win32InputMode`（`\x1b[?9001h`）与 `GetConsoleMode/SetConsoleMode`；这些是 Win10 控制台特性。
- `codex-rs/cli/src/doctor.rs:1781-1821`：`windows_console_details()` 明确读取 `ENABLE_VIRTUAL_TERMINAL_PROCESSING`/`GetConsoleCP` 等，作为环境诊断信息。

### 2.5 工具执行：非 TTY 走管道，TTY 走 ConPTY

`codex-rs/sandboxing/src/spawn.rs` 中的 `spawn_process(SpawnRequest)` 分派逻辑：

```rust
if request.sandbox == SandboxType::WindowsRestrictedToken {
    // 仅 target_os = windows：进入 codex_windows_sandbox::spawn_windows_sandbox_session_for_level(...)
    return codex_windows_sandbox::spawn_windows_sandbox_session_for_level(...).await.map(finish_spawn);
}

let spawned = if tty {
    codex_utils_pty::pty::spawn_process(...)      // ConPTY 路径
} else if request.stdin_open {
    codex_utils_pty::pipe::spawn_process(...)     // 普通管道路径
} else {
    codex_utils_pty::pipe::spawn_process_no_stdin(...)
};
```

- `codex-rs/core/src/unified_exec/process.rs:29-31` 使用 `ExecCommandSession`（`= ProcessHandle`）与 `SpawnedPty`，由 `core/src/unified_exec/process_manager.rs:1556` 调 `codex_sandboxing::spawn_process`。unified_exec 的 TTY 模式在 Win7 会失败。
- `codex-rs/core/src/exec.rs` 的普通 exec 用 `tokio::process::Child`（管道捕获 stdout/stderr，见 `core/src/exec.rs:18` 及管道处理注释），**这是 Win7 上唯一现实的执行路径**。

### 2.6 Windows 沙箱（默认关闭；启用路径是 Win10+）

- `codex-rs/protocol/src/sandbox.rs:29-35`：

```rust
pub enum SandboxType {
    None,
    MacosSeatbelt,
    LinuxSeccomp,
    WindowsRestrictedToken,
    WindowsMxc,
}
```

- `codex-rs/protocol/src/config_types.rs:310-319`：

```rust
pub enum WindowsSandboxLevel {
    #[default]
    Disabled,
    RestrictedToken,
    Elevated,
}
```

  即 Windows 沙箱默认 `Disabled`（没有沙箱）。
- `codex-rs/windows-sandbox-rs/Cargo.toml`：`windows = "0.58"`（`Win32_NetworkManagement_WindowsFirewall`、`Win32_System_Com`、`Win32_System_Variant`、`Win32_Foundation`）；`windows-sys` 打开的特性包括 `Win32_Storage_Packaging_Appx`、`Win32_Security(_Authorization/_Cryptography/_Authentication_Identity)`、`Win32_System_JobObjects`、`Win32_System_RemoteDesktop`、`Win32_System_StationsAndDesktops`、`Win32_System_Services`、`Win32_NetworkManagement_WindowsFilteringPlatform`、`Win32_System_Diagnostics_ToolHelp`、`Win32_System_Rpc`、`Win32_System_WindowsProgramming`、`Win32_System_Registry` 等。
- WFP 持久化过滤：`windows-sandbox-rs/src/wfp.rs:44-54` 使用 `FwpmEngineOpen0`、`FwpmFilterAdd0`、`FwpmProviderAdd0`、`FwpmSubLayerAdd0`、`FwpmTransactionBegin0`/`Commit0` 等（`Fwpm*` 过滤引擎；持久化 provider/sublayer/filter，`FWPM_FILTER_FLAG_PERSISTENT` 等）。
- 受限令牌：`windows-sandbox-rs/src/token.rs:501` 调用 `CreateRestrictedToken`。
- Appx/打包身份：`windows-sandbox-rs/src/package_identity.rs:9` 引入 `GetPackageFamilyName`；`windows-sandbox-rs/src/app_package.rs:20` 引入 `GetPackageFullName`；`windows-sandbox-rs/src/proc_thread_attr.rs:9,104` 使用 `PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY` 与 `PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_*`。
- 打包服务 / WinRT：`windows-sandbox-service/src/registered_runtime.rs:23-29` 引入 `windows::Management::Deployment::PackageManager`、`windows::ApplicationModel::Package`、`RoInitialize` 等；`package_lifecycle.rs:22-29` 使用 `Package`、`PackageCatalog`、`PackageUninstallingEventArgs`、`RO_INIT_MULTITHREADED`；`registered_runtime.rs:96` 处理 `IO_REPARSE_TAG_APPEXECLINK`。`cli/src/sandbox_setup.rs:20,104,110` 为 elevated Windows sandbox 的 provisioning 入口（`set_windows_sandbox_mode("elevated")`）。
- 卸载路径还调用 COM 防火墙策略：`windows-sandbox-rs/src/uninstall_windows/firewall.rs` 使用 `INetFwPolicy2`/`NetFwPolicy2`。
- 结论：Windows 沙箱的“legacy (restricted token)”与“elevated”两条路径都建立在 Win8/Win10 才有的能力上（AppContainer/Appx API、打包服务、私有桌面进程属性、WFP 持久化策略等）；Win7 上应整体禁用。

### 2.7 V8 / code-mode（Win7 上无法运行）

- `codex-rs/Cargo.toml:596`：`v8 = "=152.2.0"`（另见 `:713` 的 openai fork git 覆盖）。
- `codex-rs/code-mode-runtime/Cargo.toml:33`：`v8 = { workspace = true, features = ["v8_enable_sandbox"] }`。
- `codex-rs/code-mode-host/Cargo.toml:24` 依赖 `codex-code-mode-runtime`，`codex-rs/code-mode-host/src/grpc_transport.rs:32` 显示 `codex-code-mode-host listening on http://...`；它是独立进程 `codex-code-mode-host.exe`（发布流水线 `rust-release-windows.yml` 的 primary/app-server bundle 均包含它；`scripts/install/install.ps1:769-773` 也校验 `bin\codex-code-mode-host.exe`）。
- 外部对照：Node.js 18.0.0 发布说明（<https://nodejs.org/en/blog/release/v18.0.0>）写明 V8 10.1 对应 Chromium 101；Chrome 109（2023-01）是最后一个支持 Win7/8.1 的 Chrome 版本（Mozilla 支持页亦确认 Chrome 与 Edge 已结束对 Win7/8/8.1 的支持）。V8 `152.2.0` 属于远超 Chrome 109 的现代 Chromium 世代，**无法在 Windows 7 上构建/运行**。因此 `codex-code-mode-host.exe`（以及依赖它的 code-mode 能力）在 Win7 分支中必须剔除或禁用。

### 2.8 桌面端 / `codex app`（Microsoft Store 安装包）

- `codex-rs/cli/src/main.rs` 的 `Subcommand::App`（`#[cfg(any(target_os = "macos", target_os = "windows"))] App(app_cmd::AppCommand)`）→ `cli/src/app_cmd.rs:15-27` → `cli/src/desktop_app::run_app_open_or_install`。
- `codex-rs/cli/src/desktop_app/windows.rs:6-7`：

```rust
const CODEX_WINDOWS_INSTALLER_URL: &str =
    "https://get.microsoft.com/installer/download/9PLM9XGG6VKS?cid=website_cta_psi";
```

  即 Windows 桌面端通过 Microsoft Store 安装（MSIX/Appx 打包，Win10+），Win7 无法使用。

### 2.9 安装脚本 / npm 包装器（Win7 上的额外障碍）

- `codex-cli/package.json`：`"engines": { "node": ">=16" }`，`"bin": { "codex": "bin/codex.js" }`；`bin/codex.js` 使用 ESM `import`，并按平台映射到 `@openai/codex-win32-x64` / `@openai/codex-win32-arm64`。
- 根 `package.json`：`"engines": { "node": ">=24.22.1", "pnpm": ">=10.34.5" }`（构建 monorepo 的工具要求）。
- `scripts/install/install.ps1`：
  - 第 949 行：`if (-not [Environment]::Is64BitOperatingSystem) { ... "Codex requires a 64-bit version of Windows." }`（Win7 x64 可满足；32 位 Win7 直接不支持）。
  - 第 954 行：`$architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture`（`RuntimeInformation` 在 .NET Framework 4.7.1+ 才有；Win7 默认 .NET 3.5/4.x 旧版需手动升级）。
  - 第 1112 / 1119 行：`tar -xzf $archivePath -C $stagingDir`（Windows 10 1803+ 才内置 bsdtar；Win7 没有 `tar.exe`）。
  - 脚本还检查 `codex.exe`、`bin\codex-code-mode-host.exe`、`codex-path\rg.exe`、`codex-resources\codex-command-runner.exe`、`codex-resources\codex-windows-sandbox-setup.exe` 等（约 769-780 行）。
  - Windows 7 自带的是 PowerShell 2.0：没有 `Invoke-WebRequest` / `irm`（`-UseBasicParsing`、`-TimeoutSec` 也要 PS 3+）；即便装上 WMF 5.1（Win7 SP1 可装），`tar.exe` 与 .NET 4.7.1+ 仍需额外安装或改为手工解压 zip。
- 外部确认（Node.js 官方 issue nodejs/node#35430 中维护者评论）：
  > "Support for Windows 7 was removed in #31954 (for Node.js v14.0.0) ... Partially reverted in #33176 (in Node.js 14.5.0). The msi installer is still blocked on Windows 7 but the 7z/zip and/or exe downloads are not if an environment variable is set."
  - 结合 Node.js 18.0.0 发布说明（<https://nodejs.org/en/blog/release/v18.0.0>）：
    > "Node.js does not support running on operating systems that are no longer supported by their vendor. For operating systems where their vendor has planned to end support earlier than April 2025, such as Windows 8.1 (January 2023) and Windows Server 2012 R2 (October 2023), support for Node.js 18 will end at the earlier date."
  - 结论：`codex-cli` 的 npm 包装器要求 Node ≥ 16，不可能在 Win7 上获得官方 Node.js 支持；Win7 场景应使用独立 exe 而不是 npm 包。

### 2.10 其它 Windows 相关实现（Win7 风险点）

- `codex-rs/uds/src/lib.rs`：Windows 下用 `uds_windows` 把 Unix socket 映射为命名管道（这部分 Win7 可用）；但 `uds/src/windows_peer.rs` 使用 `SIO_AF_UNIX_GETPEERPID`（Win10 1803 才有的 AF_UNIX ioctl）获取对端 PID，Win7 上该调用会失败/返回错误，需要降级为忽略 peer PID。
- `codex-rs/cli/src/doctor/windows_dev_drive.rs`：检查 Windows Dev Drive（build ≥ 22621），低版本会返回 `"Windows Dev Drives are unavailable on this Windows version"`（优雅降级，不是阻塞）。
- `codex-rs/utils/sleep-inhibitor/src/windows_inhibitor.rs`：使用 `PowerCreateRequest` / `PowerSetRequest` / `PowerClearRequest`（Power Management API，Win7+ 可用，前提是 Win7 上存在相应导出）。
- 其它 `windows-sys` 导入（非测试代码）还包括：
  - `Win32::Storage::Packaging::Appx`（`FindPackagesByPackageFamily` / `GetPackageFamilyName` / `GetPackageFullName`）；
  - `Win32::System::Console`（`CreateConsoleScreenBuffer`、`GetConsoleScreenBufferInfoEx`、`PeekConsoleInputW`、`ReadConsoleInputW`、`WriteConsoleInputW`、`WriteConsoleW`、`ResizePseudoConsole`、`HPCON`、`ENABLE_VIRTUAL_TERMINAL_PROCESSING`）；
  - `Win32::System::Threading`（`CreateProcessAsUserW`、`CreateProcessWithLogonW`、`InitializeProcThreadAttributeList`、`UpdateProcThreadAttribute`、`PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY` 等）；
  - `Win32::System::RemoteDesktop`（`WTSEnumerateSessionsW`、`WTSQueryUserToken`、`WTSQuerySessionInformationW`、`WTSINFOEXW`…）；
  - `Win32::System::StationsAndDesktops`（`CreateDesktopW`、`OpenDesktopW`、`GetProcessWindowStation`…）；
  - `Win32::System::Services`（`RegisterServiceCtrlHandlerExW`、`StartServiceCtrlDispatcherW`…）；
  - `Win32::NetworkManagement::WindowsFilteringPlatform`（`Fwpm*`，见上）；
  - `Win32::System::Power`、`JobObjects`、`Pipes`（命名管道）、`WinHttp`（`WinHttpGetIEProxyConfigForCurrentUser` / `WinHttpGetProxyForUrl`，Win7 SP1 可用）、`WinSock`、`NetManagement`（`NetUserAdd`/`NetLocalGroupAdd`）、`LSA`、DPAPI（`CryptProtectData`/`CryptUnprotectData`）、EventLog、ToolHelp、IO（`CancelIoEx`、`DeviceIoControl`）、`Memory::CreateFileMappingW` + `SEC_IMAGE_NO_EXECUTE`、`SystemServices::IO_REPARSE_TAG_APPEXECLINK` 等。
  - 这些导入大部分集中或服务于 Windows 沙箱 / 打包服务 / 私有桌面 / 控制台；移除沙箱与 V8/桌面端后，剩余普通 CLI 代码对 Win7 的 API 兼容性会好很多，但仍需逐项排查（尤其是上层依赖 crate 内部可能调用 Win8+/Win10 API）。

### 2.11 平台相关依赖版本（来自 `codex-rs/Cargo.lock`）

| crate | 版本 |
| --- | --- |
| mio | 1.2.4 |
| tokio | 1.52.3 |
| windows-sys | 0.48.0 / 0.52.0 / 0.59.0 / 0.60.2 / 0.61.2 |
| windows | 0.58.0 / 0.62.2 |
| aws-lc-rs | 1.18.1 |
| rustls | 0.23.46 |
| v8 | 152.2.0 |
| portable-pty | 0.9.0 |
| crossterm | 0.29.0 |
| ratatui | 0.30.2 |
| keyring | 3.6.3 |
| libsqlite3-sys | 0.39.1 |
| ring | 0.17.14 |
| reqwest | 0.12.28 / 0.13.4 |
| hyper | 1.11.1 |
| socket2 | 0.5.10 / 0.6.3 |
| notify | 8.2.0 |
| arboard | 3.7.0 |
| webbrowser | 1.2.4 |

其中 `v8 152.2.0`、`windows 0.62.2`、`tokio 1.52.3`、`mio 1.2.4`、`aws-lc-rs 1.18.1` 等现代版本大概率要求高于 rustc 1.77 的 MSRV，且部分可能在内部使用 Win8+/Win10 API；降级到能配合 rustc ≤ 1.77 + Win7 的旧版本是裁剪分支的主要工作量之一（需要 `cargo tree` / `cargo metadata` 逐项核对，本分析未实际执行降级编译）。

---

## 3. 外部事实核对（Win7 生态上限）

| 事项 | 事实 | 来源 |
| --- | --- | --- |
| Rust Windows 目标最低 OS | Rust 1.78 把 `x86_64-pc-windows-msvc`、`i686-pc-windows-msvc`、`x86_64-pc-windows-gnu`、`i686-pc-windows-gnu` 等目标的最低要求提升到 **Windows 10** | Rust Blog "Announcing Rust 1.78.0"（2024-05-02）<https://blog.rust-lang.org/2024/05/02/Rust-1.78.0/> |
| Python 最后支持 Win7 的版本 | **Python 3.8 系列**；3.8.10（2021-05-03）是最后一个常规维护版 + 最后一个提供 Windows 二进制的版本，后续 3.8.11–3.8.20 仅源码安全更新；Python 3.8 于 2024-10-07 EOL | python.org 3.9.0 发布页：*"The installer now also actively disallows installation on Windows 7. Python 3.9 is incompatible with this unsupported version of Windows."* <https://www.python.org/downloads/release/python-390/>；python.org 3.8.10 发布页：*"Python 3.8.10 is the final regular maintenance release. Starting now, the 3.8 branch will only accept security fixes and releases of those will be made in source-only form until October 2024."* <https://www.python.org/downloads/release/python-3810/>；endoflife.date/python：*"Python 3.8 was the last version to support Windows 7."* |
| Node.js 与 Win7 | Node.js 自 v14.0.0 移除 Win7 支持（14.5.0 部分回退），MSI 安装器仍阻止 Win7；Node 18.0.0 发布说明声明只支持厂商仍支持的 OS（Win8.1/Server 2012 R2 也提前结束） | nodejs/node#35430 维护者评论；Node.js 18.0.0 发布说明 <https://nodejs.org/en/blog/release/v18.0.0> |
| Win7 上的浏览器 | Chrome 109 是最后支持 Win7/8.1 的 Chrome（2023 年初结束）；Firefox 115 是最后支持 Win7/8/8.1 的 Firefox（ESR 115 维护期由 Mozilla 决定） | Mozilla 支持页 <https://support.mozilla.org/en-US/kb/firefox-users-windows-7-8-and-81-moving-extended-support>；Chrome 109 为多个来源确认 |
| V8/Chromium 世代 | `codex-rs` 使用 V8 `152.2.0`；Node 18（2022）用的是 V8 10.1（Chromium 101）；Chrome 109 已是 Win7 最后版本，V8 152 远晚于该世代 | `codex-rs/Cargo.toml:596`、`codex-rs/Cargo.lock`、Node 18.0.0 发布说明 |
| Win7 生命周期 | 微软官方支持已于 2020-01-14 结束；扩展安全更新（ESU）于 2023-01-10 结束 | Microsoft Windows 7 生命周期公告（公开常识） |
| Pydantic 2.12 | 2.12 已放弃 Python 3.9（即要求 Python ≥ 3.10） | PyPI `pydantic` 页面："This release drops support for Python 3.9 and adds support for Python 3.15." |
| MCP Python SDK | 官方 Python SDK 要求 `requires-python = ">=3.10"` | modelcontextprotocol python-sdk（PyPI `mcp` / GitHub pyproject.toml） |

---

## 4. Windows 7 上具体会坏在哪里（按运行链路）

1. **构建阶段（最先失败）**
   - 当前仓库的 `rust-toolchain.toml` 固定 `1.99.1`，`Cargo.toml` 声明 `edition = "2024"`；Rust 1.78+ 的 Windows 标准库最低要求 Win10。
   - 即使在 Win7 上装旧 rustc（≤ 1.77）也不行：edition 2024 需要 1.85+；workspace 依赖（tokio 1.52、mio 1.2、windows 0.62、aws-lc-rs 1.18、v8 152 等）远超 1.77 时代。因此 **不能靠“换个 rustc 版本”在当前源码上直接编译出 Win7 二进制**。
   - CI/发布只产出 `x86_64-pc-windows-msvc` 与 `aarch64-pc-windows-msvc`（Win10+），无 i686。

2. **启动 / 交互 TUI 阶段**
   - `codex`（无子命令）进入 TUI → `ensure_virtual_terminal_processing()` 在 Win7 conhost 上 `SetConsoleMode(ENABLE_VIRTUAL_TERMINAL_PROCESSING)` 失败 → 返回 `Err`（`tui.rs:263` 使用 `?`）。
   - 即使走 Windows Terminal / ConEmu 等第三方终端提供 ANSI，只要进程内部仍调用 ConPTY（`utils/pty`），`CONPTY` 的 `lazy_static!` 初始化会因 `kernel32.dll` 无 `CreatePseudoConsole` 导出而失败（`psuedocon.rs:90-96`）。

3. **工具执行阶段**
   - 普通 `shell` 工具通过 `tokio::process::Command` 管道执行（`core/src/exec.rs`；`sandboxing/src/spawn.rs` 的非 `tty` 分支），理论上不依赖 ConPTY，是 Win7 上最可行的部分。
   - `unified_exec` / 需要交互式 TTY 的命令走 `spawn_pty_process` → `ConPtySystem` → 失败（`core/src/unified_exec/process.rs` + `core/src/unified_exec/process_manager.rs:1556`）。

4. **沙箱阶段**
   - Windows 沙箱默认 `Disabled`（`config_types.rs:310-319`），所以默认不会因沙箱崩溃；但如果管理员/用户启用 `windows.sandbox = restricted-token/elevated`，会进入 `windows-sandbox-rs` / `windows-sandbox-service` 的 Win8/Win10 API 路径（`CreateRestrictedToken`、WFP `Fwpm*`、`GetPackageFamilyName`/`GetPackageFullName`、Appx/WinRT `PackageManager`、`PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY`、打包服务等）→ 在 Win7 上失败或不可用。
   - 必须在 Win7 上禁用 Windows 沙箱（等价于 `danger-full-access` / 无 OS 级隔离），这会带来安全风险。

5. **code-mode / V8**
   - `codex-code-mode-host.exe`（`v8 = 152.2.0`）在 Win7 上无法运行；`codex-rs/core/Cargo.toml:32` 与 `app-server/Cargo.toml:45` 依赖 `codex-code-mode`（客户端侧），实际执行由 `codex-code-mode-host` 承担，需整体禁用/不启动。

6. **登录与网络**
   - ChatGPT 登录会尝试打开默认浏览器进行 OAuth；Win7 上最后的浏览器是 Chrome/Edge 109 与 Firefox 115 ESR（Mozilla 页面确认），现代登录页（尤其依赖新 JS/WebAuthn 的页面）兼容性不确定；建议改用 API Key 认证。
   - Codex 使用 `rustls 0.23.46` + `aws-lc-rs 1.18.1`（TLS 不依赖系统 Schannel，理论上不受 Win7 老 TLS 栈限制），但 `rustls-native-certs` 依赖系统根证书库；长期未更新的 Win7 根证书可能缺失新 CA，需要导入最新根证书或改用内置根证书方案。
   - `WinHttp` 代理探测 API（`WinHttpGetIEProxyConfigForCurrentUser`/`WinHttpGetProxyForUrl`）在 Win7 SP1 上存在，但系统代理设置/IE 选项需可用。

7. **安装与分发**
   - 官方 `install.ps1` 需要 PowerShell 3+ 的 `irm`/`Invoke-WebRequest`（Win7 默认 PS 2.0）、.NET Framework 4.7.1+ 的 `RuntimeInformation.OSArchitecture`、以及 `tar.exe`（Win10 1803+ 才内置）；Win7 直接执行 `powershell -ExecutionPolicy ByPass -c "irm https://chatgpt.com/codex/install.ps1 | iex"` 会在多个点失败。
   - `npm install -g @openai/codex` 要求 Node ≥ 16（Win7 上官方 Node 支持停在 14 之前）；即便用 Node 旧包+ `NODE_SKIP_PLATFORM_CHECK` 等 hack 绕过，npm 包装器最终仍会 spawn 出 Win10+ 的 `codex.exe` → 仍失败。
   - 因此 Win7 发行物只能是“手工解压的独立 zip/exe”，且必须由 Win7 兼容版本编译出来。

8. **其它代码路径**
   - `uds/src/windows_peer.rs` 的 `SIO_AF_UNIX_GETPEERPID`（Win10 1803+）需要忽略失败。
   - `codex app` 桌面端：Microsoft Store 安装器（Win10+），Win7 不可用。
   - `codex doctor`、自动更新（standalone update / standalone installer）、后台 daemon 等 Windows 集成功能依赖 Win10 环境或新 PowerShell/tar，需要单独禁用或重写。

---

## 5. 如果一定要在 Win7 上使用 Codex：可行路线

### 方案 A（推荐，免改源码）：把 Codex 跑在 Win10+/Linux 远端，Win7 只做终端/瘦客户端

- 在另一台 Win10+/Linux 机器（或局域网服务器 / 虚拟机 / 容器）上运行 Codex CLI（`codex` TUI、`codex exec`、`codex app-server` 等）。
- Win7 端仅需一个终端（PuTTY、MobaXterm、ConEmu 等支持 ANSI/UTF-8 的终端或 SSH 客户端）通过 SSH 连接到远端会话；或在 Win7 上运行一个极简客户端连接远端 `codex app-server`（JSON-RPC over stdio/WebSocket，协议 schema 在 `codex-rs/app-server-protocol/schema/json`，相关 crates：`app-server`、`app-server-protocol`、`app-server-remote-client`、`exec-server`）。
- 优点：**零 codex 源码改造**，获得完整最新功能与安全修复；Win7 端无编译/兼容性负担。
- 限制：远端机需要可访问代码工作区（可通过 SMB 共享、同步/镜像工作区，或在远端 Linux 上挂载共享目录）；需要网络与认证（远端浏览器登录 ChatGPT 或 API Key）；离线单机 Win7 场景不适用。
- 若必须在 Win7 本地编辑同一份文件，可让远端 Codex 操作通过网络共享挂载的 Win7 目录（注意文件锁/路径/权限差异），或使用 `git` 同步。

### 方案 B：裁剪一个 “codex-win7-lite” 分支（可行但工程量大）

目标：只做 **Win7 SP1 x64 本地单机非交互/管道工具执行版**，放弃 TUI 完整体验、沙箱、code-mode(V8)、桌面端、Windows 打包服务。

1. **选择可编译的历史基线**
   - 当前 2026 年的源码（Rust 1.99.1 + edition 2024）无法用 rustc ≤ 1.77 编译；最现实的是从 git 历史中找一个 **Rust 1.78（2024-05）之前、工具链 ≤ 1.77、且仍使用 edition 2021** 的 Codex 旧版本（当前仓库是浅克隆，需要先 `git fetch --unshallow` 或拉取历史 tag 再查 `rust-toolchain.toml`/`Cargo.toml`）。
   - 或硬着头皮把当前 workspace 回退到旧 edition + 旧依赖：工作量远大于选旧基线，不建议。
   - 构建环境：Win10/11 + VS 2019 build tools（MSVC v142，Win7 兼容）+ rustup toolchain ≤ 1.77 + `x86_64-pc-windows-msvc` 目标；或 Win7 + VS2019。链接器需使用支持 Win7 子系统的 Windows SDK；`aws-lc-rs`/`ring`/`libsqlite3-sys` 等 C/C++ 依赖需在旧 MSVC 上编译通过（必要时改用 `ring` 而非 `aws-lc-rs`）。

2. **删除 / 替换 Win10-only 子系统**
   - `codex-rs/utils/pty/src/win/psuedocon.rs` + `conpty.rs`：移除 ConPTY 实现；Windows 下改用 **winpty**（如捆绑 winpty-agent/winpty.dll 作为 PTY 后端，Git for Windows/mintty 在 Win10 之前就是这样在 Win7 上跑终端程序的）或直接把 TTY 路径改为 pipe。
   - `codex-rs/tui/src/tui.rs` 的 `ensure_virtual_terminal_processing()` 与 `tui/windows_console.rs` 的 VT input 模式：在 Win7 上不可用。若保留 TUI，需要通过 winpty/ConEmu 提供的 ANSI 支持并移除 `SetConsoleMode` 调用（或仅接受“在 ConEmu 内通过 winpty 运行”的约束）；更简单的是砍掉 TUI，只做行式 REPL/纯文本输出（类似 `codex exec` 或 `--no-tui` 前端）。
   - 删除 `windows-sandbox-rs`、`windows-sandbox-service`、`cli/src/sandbox_setup.rs` / `sandbox_uninstall.rs` / 所有 `WindowsRestrictedToken` / `WindowsMxc` 分支与平台沙箱选择逻辑；`sandboxing/src/spawn.rs` 仅保留无沙箱分支（`SandboxType::None`）。移除 `PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY`、`PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_*`、`GetPackageFamilyName`/`GetPackageFullName`、`FindPackagesByPackageFamily`、Appx/WinRT 相关代码。
   - 删除/不构建 `codex-code-mode-host`（`v8`）、`code-mode-runtime`；关闭 `core`/`app-server` 对 `codex-code-mode` 的相关功能路径。
   - 删除 `desktop_app/` 的 `codex app` 入口（Microsoft Store 安装器，Win7 不可用）。
   - `uds/src/windows_peer.rs`：Win7 上忽略 `SIO_AF_UNIX_GETPEERPID` 的失败（或绕过 peer PID 查询）。
   - `doctor` 中读取 `ENABLE_VIRTUAL_TERMINAL_PROCESSING` 的诊断可在 Win7 上安全降级（只是显示 false，不阻塞）；Dev Drive 检查已自降级。

3. **依赖与功能裁剪**
   - 降级 Cargo.lock 中所有 MSRV > 1.77 的 crate（tokio、mio、windows-sys/windows、rustls/aws-lc-rs、reqwest、sqlx/libsqlite3-sys 等）到旧版本；逐个 `cargo build` 验证；遇到 Win10-only API 的依赖就替换或 patch。
   - TLS：优先 `rustls` + `ring`（旧版）并内置 webpki-roots，避免依赖 Win7 过期的系统根证书；代理探测用 `WinHttp` 旧 API（Win7 SP1 可用）。
   - 认证：仅支持 API Key（配置/环境变量），去掉/不显示浏览器 OAuth 登录（Win7 浏览器太旧）。
   - 模型/接口与上游保持同步（OpenAI Responses API / WebSocket 等只要 rustls 能建连即可），但上游协议变化需要 follow。

4. **安装与分发**
   - 输出 zip：`codex.exe` + `rg.exe`（+ 可选 winpty 文件），用批处理/PowerShell 2 兼容脚本解压并加入 PATH；不依赖 `tar.exe`、PS 3+、.NET 4.7.1+。
   - 仅支持 Win7 SP1 x64（x86_64-pc-windows-msvc）；不支持 Win7 32 位、ARM64。

5. **工作量与风险评估（粗略估计）**
   - 最小 `codex exec` + 管道 shell 工具 + 简单交互 REPL：**约 2–4 人月**（取决于历史基线是否还能在 rustc 1.77 下干净编译以及依赖降级数量；若从当前 2026 代码回退，工期会显著增加）。
   - 接近完整 TUI（通过 winpty/ConEmu）、多代理、MCP、大量 Windows 特性：**显著更高（数人月起）**，且需持续跟进上游。
   - **安全风险**：Win7 本身自 2020 年停止安全更新（ESU 至 2023-01）、Python 3.8 自 2024-10 EOL；无 Windows 沙箱意味着 Codex 执行的 shell 命令没有 OS 级隔离；不建议把此方案用于联网生产环境。

### 方案 C：非官方兼容层（VxKex / Windows 7 Extended Kernel）——仅实验，不推荐生产

- VxKex 等第三方内核/API 扩展可让部分 Win10 程序在 Win7 上运行，但属于非官方、需要额外驱动/系统修改，存在不稳定与安全风险。
- 它不保证覆盖 ConPTY、控制台 VT、Appx/WinRT 打包服务、V8 的 Win10 API 依赖；`codex-code-mode-host.exe`（V8 152）、Store 桌面端、Windows 沙箱大概率仍不可用；每个二进制需要单独配置，升级即失效。
- 仅作技术验证/实验用途；**不建议作为可交付方案**。

### 方案 D：Win7 轻客户端 + 远程 app-server（与方案 A 互补）

- 如果希望 Win7 端有“自己的 UI”，可用 Win7 上已有的运行时写一个很薄的客户端：
  - Python 3.8.10（标准库 `ssl`/`socket`/`subprocess`，或 `websockets` 旧版本）或 C#/.NET Framework 4.x；
  - 通过 WebSocket/TCP/stdio 连接远程 `codex app-server`（JSON-RPC 协议），复用远程完整 Codex 能力；
  - 协议定义在 `codex-rs/app-server-protocol`（含生成的 JSON schema：`codex-rs/app-server-protocol/schema/json`）。
- 优点：不改 codex 源码、Win7 端内存/CPU 占用小、可避开浏览器旧版本问题（客户端直连）；缺点：需要远程主机和协议适配；适合有内网服务器/虚拟机的场景。

---

## 6. Python 专项回答

### 6.1 纠正版本：Win7 最高支持 **Python 3.8.x**，不是 3.18

- 历史上没有 “Python 3.18 支持 Win7” 这回事：Python 3.9.0（2020-10-05）发布页明确写道：

  > "The installer now also actively disallows installation on Windows 7. Python 3.9 is incompatible with this unsupported version of Windows."
  > —— <https://www.python.org/downloads/release/python-390/>

- **Python 3.8.10（2021-05-03）** 是 3.8 系列的最后一个常规维护版，也是最后一个提供 Windows 安装包（64-bit / 32-bit installer、embeddable zip）的版本：

  > "Python 3.8.10 is the final regular maintenance release. Starting now, the 3.8 branch will only accept security fixes and releases of those will be made in source-only form until October 2024."
  > —— <https://www.python.org/downloads/release/python-3810/>

- 3.8.11 到 3.8.20 只有源码安全发布（无官方 Windows 安装包）；Python 3.8 已于 **2024-10-07 EOL**（3.8.10 页面顶部 EOL 提示，endoflife.date/python：“Python 3.8 was the last version to support Windows 7.”）。
- 结论：Win7 SP1 上能装的最新官方 Python == **3.8.10**（x64 建议；32 位安装包也存在）。用 3.9+ 安装器会被拒绝；用 3.10+ 的 embeddable/第三方非官方构建不属于官方支持，本文不建议。

### 6.2 Codex Agent 是否需要 Python 做工具支撑？

**不需要。** Codex CLI 是 Rust 原生二进制，工具执行（`shell`、`apply_patch`、MCP client 等）不依赖 Python：

- 在 `codex-rs` 中 grep `\bpython\b`（`*.rs`、`*.toml`），生产代码没有 Python 依赖；命中仅出现在：
  - `app-server-test-client/src/lib.rs:203`（测试客户端注释 "defaults to a simple python command"）；
  - 多个测试 fixture（`app-server/tests/...`、`core/tests/...`、`core/tests/common/hooks.rs`、`ext/skills/..._tests.rs` 等）；
  - 文档/工具生成注释（`app-server-protocol/src/export.rs:1127`）。
- `codex-rs/core/src/exec.rs` 通过 `tokio::process::Command` 直接执行 shell 命令，Python 只是很多开发者本机已安装的“可被 shell 调用的外部程序”，不是 Agent 的运行时依赖。
- 所以：**在 Win7 上运行 Codex 二进制与是否安装 Python 无关**；装不装 Python 只影响你用 Python 写的 MCP server / hook / skill 脚本 / 你自己的开发工具。

### 6.3 哪些“Python 相关”场景在 Win7 上会受限？

| 场景 | 是否能用于 Win7 | 说明 |
| --- | --- | --- |
| 官方 Python SDK `openai-codex`（`sdk/python`） | **不能直接安装** | `sdk/python/pyproject.toml`: `requires-python = ">=3.10"`；依赖 `pydantic>=2.12`（2.12 已放弃 Python 3.9，要求 ≥3.10）、`packaging>=26.2`、`openai-codex-cli-bin==0.153.4`（`sdk/python-runtime/pyproject.toml` 同样 `requires-python = ">=3.10"`，且捆绑的 CLI 是 Win10+ 二进制）。 |
| 在 Win7 的 Python 3.8 上回退/改造 SDK | 理论可行但性价比低 | 需重写 3.10 语法（`X | Y` 运行期类型、`match`、内置泛型等）、降级 pydantic/packaging 等依赖，而且 `openai-codex-cli-bin` 里的 `codex.exe` 仍是 Win10+ 版本（除非替换为方案 B 的 Win7-lite exe）；不推荐。 |
| 自己在 Win7 上用 Python 3.8.10 调用/Wrap Codex | 可行 | 用 `subprocess` 调 `codex exec`/`codex app-server`；或方案 D 中自写 app-server JSON-RPC 客户端。注意 Python 3.8 已 EOL、缺现代类型语法与安全更新。 |
| Python 写的 MCP server | 受限 | Codex 通过内置 MCP client（`rmcp-client`）把 MCP server 当独立进程启动；只要该 server 能在 Win7 的 Python 3.8.10 跑起来即可，但官方 `mcp` Python SDK要求 Python ≥3.10（需用旧版本或手写 JSON-RPC stdio server）；现代第三方包多数已放弃 3.8，必须固定旧版本。 |
| hooks / skills 调用 `python` 脚本 | 可用但受 3.8 语法/包限制 | 写 3.8 兼容代码（避免 `match`、`X | Y` 运行期类型、`list[str]` 运行期注解等）；在 Win7 上实测。 |
| Python 作为 Codex 本体依赖 | 不需要 | 见上：Rust 原生 CLI，无 Python 运行时依赖。 |

### 6.4 Win7 上使用 Python 的实操建议

- 安装 **Python 3.8.10 x64**（Win7 SP1 x64；若必须 32 位则用 3.8.10 32-bit installer）；不要尝试 3.9+ 官方安装器。
- 为其准备 `pip` + 约束文件，把第三方包锁到仍支持 3.8 的版本（3.8 已 EOL，很多 2025+ 发布的新版本要求 ≥3.9/3.10，直接 `pip install -U` 会失败或升级到不兼容版本）。
- 尽量把需要新 Python 的 MCP server / 工具放在远端（方案 A/D），Win7 端仅保留 Python 3.8 能跑的轻量脚本；或把工具改写为 Rust 旧工具链 / 批处理 / PowerShell 2 兼容脚本。
- 如果只是让 Agent 执行 Python 代码：任何在 PATH 里的 `python.exe`（3.8.10）都能被 `shell` 工具调用，Agent 不关心 Python 版本；但生成的代码/安装的包需兼容 3.8。

---

## 7. 建议（按场景选型）

1. **只是想在 Win7 上使用 Codex（推荐）**：方案 A（远端 Win10+/Linux 跑 codex，Win7 用 SSH 终端）或方案 D（Win7 轻客户端连远程 app-server）。不改 codex 源码、不损失功能、可随上游更新。需要准备一台常开的 Win10+/Linux 主机（局域网 / 虚拟机 / 容器均可）。
2. **必须在 Win7 单机离线运行**：接受“功能裁剪 + 无沙箱 + 月级工作量”的前提，走方案 B：选 Rust ≤1.77 的历史基线，砍掉 ConPTY/沙箱/V8/桌面端，只保留 pipe 执行与最小 UI；不要用于高风险/联网生产环境。可考虑把方案 B 的成果接到远程模型/本地模型（如 LM Studio/Ollama 等 OpenAI 兼容端点，如果其自身也支持 Win7 则另说——本项目只分析 codex 侧）。
3. **不要做的事**：不要直接把当前 release 的 `codex.exe`/npm 包装器/`install.ps1` 拿到 Win7 上试（必定失败）；不要指望在 Win7 上用 Python 3.9+ 或官方 `openai-codex` Python SDK（3.10+）；不要把 VxKex 当作生产方案。
4. **若将来要评估方案 B 的实际可编译性**：第一步是 `git fetch --unshallow`（或取历史 tag），在 `git log` 里找 `rust-toolchain.toml` channel ≤ 1.77 的提交，然后尝试 `cargo check -p codex-cli --no-default-features`（需要先确定哪些 crate/feature 要剔除）；本报告未执行该历史回溯与实机 Win7 测试，因为当前仓库是浅克隆且本机不是 Win7 构建环境。

---

## 8. 验证方法与证据索引

本次分析实际执行的主要命令（均可在 `D:\myProject\codex` 复现）：

```powershell
git -C D:\myProject\codex log --oneline -1          # e5704dc1 ...
rg -n "Windows 11" D:\myProject\codex\docs\install.md  # 第 7 行
Get-Content D:\myProject\codex\codex-rs\rust-toolchain.toml  # channel = 1.99.1
rg -n "edition = \"2024\"" D:\myProject\codex\codex-rs\Cargo.toml  # 第 189 行
rg -n "MIN_CONPTY_BUILD|Windows 10 October 2018" D:\myProject\codex\codex-rs\utils\pty\src\win\psuedocon.rs
rg -n "ensure_virtual_terminal_processing|ENABLE_VIRTUAL_TERMINAL_PROCESSING" D:\myProject\codex\codex-rs\tui\src\tui.rs
rg -n "WindowsSandboxLevel|WindowsRestrictedToken" D:\myProject\codex\codex-rs\protocol\src
rg -n "use windows_sys::Win32::|use windows::" D:\myProject\codex\codex-rs -g "*.rs"
rg -n "requires-python" D:\myProject\codex\sdk\python\pyproject.toml D:\myProject\codex\sdk\python-runtime\pyproject.toml
rg -n "\bpython\b" D:\myProject\codex\codex-rs -g "*.rs" -g "Cargo.toml"
```

外部来源 URL：

- Rust 1.78.0 发布说明：<https://blog.rust-lang.org/2024/05/02/Rust-1.78.0/>
- Python 3.9.0 发布页（Win7 拒绝安装）：<https://www.python.org/downloads/release/python-390/>
- Python 3.8.10 发布页（最后一个带 Windows 二进制的版本，3.8 于 2024-10-07 EOL）：<https://www.python.org/downloads/release/python-3810/>
- Python 版本生命周期：<https://endoflife.date/python>
- Node.js 18.0.0 发布说明：<https://nodejs.org/en/blog/release/v18.0.0>
- Node.js Win7 支持移除讨论：<https://github.com/nodejs/node/issues/35430>
- Firefox 在 Win7/8/8.1 上的支持（115 为最后版本，Chrome/Edge 已结束支持）：<https://support.mozilla.org/en-US/kb/firefox-users-windows-7-8-and-81-moving-extended-support>
- PyPI pydantic（2.12 放弃 Python 3.9）：<https://pypi.org/project/pydantic/>
- MCP Python SDK：<https://py.sdk.modelcontextprotocol.io/>

> 备注：本报告最初为纯分析文档，未改动 codex 源码。

---

## 9. 分支 `feat/win7-support` 的落地改造（后续实现）

分支 `feat/win7-support` 基于 `main`（`e5704dc1`）新增了运行时兼容层（见 `docs/win7.md` 与 `scripts/install/install-win7.ps1`）：

- 新 crate `codex-rs/utils/windows-version`（`codex-utils-windows-version`）：调用 `ntdll!RtlGetVersion` 读取真实 build 号，提供 `build_is_windows_7` / `build_supports_conpty` / `build_supports_virtual_terminal_processing` / `build_supports_windows_sandbox` 纯谓词与运行时缓存函数，并带单元测试。
- `codex-utils-pty`：ConPTY 函数表从 `lazy_static! ... .expect(...)`（缺失导出即 panic）改为 `OnceLock<Option<ConPtyFuncs>>`，`PsuedoCon::new`/`resize` 返回明确错误；`spawn_process` 在无 ConPTY 的 Windows 上回退到 `pipe::spawn_process`。
- `codex-sandboxing`：`get_platform_sandbox` / `select_initial` 在无 Windows 沙箱能力的系统上返回 `SandboxType::None`；`spawn_process` 仅在 `conpty_supported()` 为真时走 PTY，否则走 pipe。
- `codex-core`：`prepare_windows_sandbox_config` 在不支持的系统上给出 warning 并禁用沙箱；`code_mode_host` 的 `availability()` 在 Windows 8.1 及更早系统上直接报告 code mode 不可用（V8 152 需 Win10+）。
- `codex-tui`：`ensure_virtual_terminal_processing` 在无 VT 支持的系统上，若检测到 ConEmu/ANSICON 包装器（`ConEmuANSI=ON` / `ANSICON`）则放行，否则返回可操作的错误提示（建议 ConEmu/ANSICON 或 `codex exec`）。
- `codex-uds`：`ensure_non_elevated_peer` 在 Windows 8.1 及更早系统上跳过 `SIO_AF_UNIX_GETPEERPID`（该 ioctl 需 Win10 17063+，旧系统走命名管道）。
- `codex-cli`：`sandbox setup` 与 Desktop app 安装入口在 Windows 7 上给出明确报错。
- 文档 `docs/win7.md` 与 PowerShell 2.0 兼容的 `scripts/install/install-win7.ps1`。

**边界说明**：以上改造只保证“运行时按版本降级”，没有改变“现代 Rust 工具链（1.99.1 / edition 2024 / Rust std ≥ Win10）无法产出原生 Win7 可执行文件”这一事实。

### 9.1 真正可用的 Win7 二进制：`win7-lite/`

为达成“Win7 单机可使用”，分支额外新增独立 crate `win7-lite/`（不在 `codex-rs` workspace 内，`edition = "2021"`、`rust-version = "1.70"`）：

- 用仍支持 Win7 SP1 的 **Rust 1.70.0** 工具链编译（`win7-lite/build.cmd`，`-C target-feature=+crt-static` 静态 CRT），产物 `codex-win7-lite.exe` 的 PE 头为 `machine=0x8664 / OSVersion=6.0 / SubsystemVersion=6.0`，不依赖 `vcruntime` 和 `api-ms-win-core*` 现代 API 集。
- 仅依赖 `std`、`serde_json`（版本钉死在 MSRV ≤1.70 的 `serde 1.0.197` / `serde_json 1.0.114` / `ryu 1.0.15` / `itoa 1.0.10`）和 Windows 7 自带的 WinHTTP（`winhttp.dll`）完成 HTTP/HTTPS。
- 提供 `codex-win7-lite exec`、交互式 REPL、`doctor`，通过 OpenAI 兼容 Chat Completions 接口驱动模型，并暴露 `shell` 工具（`cmd.exe /D /C`，120s 超时，输出截断）执行命令与读回结果。
- 已在本机（Win10 开发机）实测：Rust 1.70.0 构建成功；`--version`/`doctor` 正常；对本地 mock Chat Completions 服务执行 `exec "run the echo test"` 返回 `exit=0`，输出 `TOOL_OK: exit_code: 0 | stdout: | hello-from-win7-lite | stderr:`，证明完整链路可用。
- 尚未在真实 Win7 主机上运行验证；Win7 上 HTTPS 需开启 TLS 1.2 支持（系统更新/注册表），TUI 类全屏交互仍不在 lite 范围内。

### 9.2 原生 Win32 窗口界面：`codex-win7-gui.exe`

为满足“有界面的 Codex”，`win7-lite/` 在保留 CLI 的同时新增一个原生窗口程序 `codex-win7-gui.exe`（`src/bin/codex-win7-gui/`，Rust 1.70，`#![windows_subsystem = "windows"]`，PE subsystem 2）：

- 仅手写 `user32` / `gdi32` / `kernel32` FFI，不依赖 WebView2、Electron、.NET 或任何第三方 GUI crate；用到的 API 均为 Windows 7 SP1 已有接口（`CreateWindowExW`、`SetWindowLongPtrW`、`SendMessageW`、`PostMessageW`、`CreateFontW`、`SetProcessDPIAware` 等），导入表仅新增 `USER32.dll` 与 `GDI32.dll`。
- 界面：API Key（密码框）、模型、接口地址、工作目录四个输入框；只读等宽字体聊天记录区；多行输入框；`新对话` / `发送 (Ctrl+Enter)` 按钮；状态栏。输入框子类化拦截 `Ctrl+Enter` 发送，`Enter` 换行。
- 核心逻辑抽到 `src/lib.rs`，与 CLI 共用 `Config`（读取/保存 `%USERPROFILE%\.codex-lite\config.ini` + 环境变量覆盖）、`run_turn_with`、WinHTTP 和 `shell` 工具。GUI 每次发送时把四个字段保存到 `config.ini`。
- 线程模型：UI 线程独占所有 HWND；每次发送启动工作线程（`catch_unwind` 包裹）运行 `run_turn_with`，通过 `PostMessageW(WM_APP+1)` 把 `GuiEvent` 投递回 UI 线程追加显示；请求期间禁用两个按钮。
- 在 Win10 开发机上用 Win32 消息驱动实测：窗口/控件创建、发送任务、`[命令]`/`[输出]`/`Codex:` 追加、ANSI 剥离、按钮禁用/恢复、`config.ini` 保存、失败命令（exit_code 3 + stderr）、连接失败错误显示、`新对话` 重置、`Ctrl+Enter` 真实键盘事件均通过；并截图确认中文标签与布局正常。
- 明确边界：该窗口是为 Win7 专门编写的轻量原生界面，**不是** ChatGPT / Codex Desktop 的原生界面。后者是 Microsoft Store 上的独立应用（包名 `OpenAI.Codex_*`），源码不在本仓库中，要求 Windows 10+（`codex app` 在 Win8 及更早系统直接报错拒绝），无法在 Win7 上安装或复用。
