@echo off
rem Build codex-win7-lite with the Rust 1.70 toolchain (last Win7-capable line
rem before Rust 1.78 raised the Windows minimum to Windows 10).
setlocal
if "%RUSTUP_TOOLCHAIN%"=="" set RUSTUP_TOOLCHAIN=1.70.0-x86_64-pc-windows-msvc
set RUSTFLAGS=-C target-feature=+crt-static
cargo build --release --manifest-path "%~dp0Cargo.toml"
if errorlevel 1 exit /b %errorlevel%
echo.
echo Built CLI: %~dp0target\release\codex-win7-lite.exe
echo Built GUI: %~dp0target\release\codex-win7-gui.exe
