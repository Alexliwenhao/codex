//! Windows OS version detection and Windows 7 capability checks.
//!
//! Windows 7 predates several Win32 facilities that Codex relies on by default
//! on modern Windows: ConPTY (`CreatePseudoConsole`, Windows 10 1809),
//! virtual-terminal console processing (`ENABLE_VIRTUAL_TERMINAL_PROCESSING`,
//! Windows 10 1511), and the Appx/WinRT packaged sandbox service
//! (Windows 10+). Callers use the helpers below to pick a Windows 7 fallback
//! instead of hitting an `expect`/`SetConsoleMode` failure at runtime.

use std::sync::OnceLock;

/// Windows 7 RTM build number.
pub const WINDOWS_7_RTM_BUILD: u32 = 7_600;
/// Windows 7 SP1 build number (the final Windows 7 build).
pub const WINDOWS_7_SP1_BUILD: u32 = 7_601;
/// First Windows 8 build number. Anything older is treated as Windows 7.
pub const WINDOWS_8_BUILD: u32 = 9_200;
/// First Windows 10 build number.
pub const WINDOWS_10_BUILD: u32 = 10_240;
/// Windows 10 1511 (TH2): first build with `ENABLE_VIRTUAL_TERMINAL_PROCESSING`.
pub const VIRTUAL_TERMINAL_MIN_BUILD: u32 = 10_586;
/// Windows 10 1809: first build with ConPTY (`CreatePseudoConsole`).
pub const CONPTY_MIN_BUILD: u32 = 17_763;

/// Pure predicate: is `build` a Windows 7 (RTM or SP1) build number?
pub fn build_is_windows_7(build: u32) -> bool {
    build < WINDOWS_8_BUILD
}

/// Pure predicate: does `build` support ConPTY?
pub fn build_supports_conpty(build: u32) -> bool {
    build >= CONPTY_MIN_BUILD
}

/// Pure predicate: does `build` support `ENABLE_VIRTUAL_TERMINAL_PROCESSING`?
pub fn build_supports_virtual_terminal_processing(build: u32) -> bool {
    build >= VIRTUAL_TERMINAL_MIN_BUILD
}

/// Pure predicate: does `build` support the Codex Windows sandbox?
///
/// The sandbox uses Appx/WinRT package identity (`GetPackageFamilyName`,
/// `PackageManager`) and a packaged service, which are not available before
/// Windows 10.
pub fn build_supports_windows_sandbox(build: u32) -> bool {
    build >= WINDOWS_10_BUILD
}

/// Returns the running Windows build number, or `None` on non-Windows hosts
/// and when the version cannot be determined.
pub fn windows_build_number() -> Option<u32> {
    #[cfg(windows)]
    {
        imp::build_number()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Returns true when running on Windows 7 (RTM or SP1).
pub fn is_windows_7() -> bool {
    windows_build_number().is_some_and(build_is_windows_7)
}

/// Returns true when running on Windows 8.1 or older (including Windows 7).
pub fn is_windows_8_or_older() -> bool {
    windows_build_number().is_some_and(|build| build < WINDOWS_10_BUILD)
}

/// Returns true when the running Windows build has ConPTY (Windows 10 1809+).
pub fn supports_conpty() -> bool {
    #[cfg(windows)]
    {
        windows_build_number().is_some_and(build_supports_conpty)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns true when the running Windows build has native virtual terminal
/// console processing (Windows 10 1511+). Non-Windows hosts report `true`.
pub fn supports_virtual_terminal_processing() -> bool {
    #[cfg(windows)]
    {
        windows_build_number().is_some_and(build_supports_virtual_terminal_processing)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Returns true when the running Windows host can use the Codex Windows
/// sandbox (Windows 10+). Non-Windows hosts report `false`.
pub fn supports_windows_sandbox() -> bool {
    #[cfg(windows)]
    {
        windows_build_number().is_some_and(build_supports_windows_sandbox)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;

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
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }

    pub(super) fn build_number() -> Option<u32> {
        static BUILD: OnceLock<Option<u32>> = OnceLock::new();
        *BUILD.get_or_init(|| {
            let mut info = OsVersionInfoW {
                size: u32::try_from(std::mem::size_of::<OsVersionInfoW>()).ok()?,
                major: 0,
                minor: 0,
                build: 0,
                platform_id: 0,
                csd_version: [0; 128],
            };
            // SAFETY: `info` is a properly sized, writable OSVERSIONINFOW buffer.
            let status = unsafe { RtlGetVersion(&mut info) };
            (status == 0).then_some(info.build)
        })
    }
}

/// Returns the running Windows build number, or `None` on non-Windows hosts
/// and when the version cannot be determined.
pub fn cached_build_number() -> Option<u32> {
    static CACHED: OnceLock<Option<u32>> = OnceLock::new();
    *CACHED.get_or_init(windows_build_number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_7_builds_are_classified_as_windows_7() {
        assert!(build_is_windows_7(WINDOWS_7_RTM_BUILD));
        assert!(build_is_windows_7(WINDOWS_7_SP1_BUILD));
        assert!(!build_is_windows_7(WINDOWS_8_BUILD));
        assert!(!build_is_windows_7(WINDOWS_10_BUILD));
    }

    #[test]
    fn conpty_requires_windows_10_1809() {
        assert!(!build_supports_conpty(WINDOWS_7_SP1_BUILD));
        assert!(!build_supports_conpty(WINDOWS_8_BUILD));
        assert!(!build_supports_conpty(10_240));
        assert!(!build_supports_conpty(17_762));
        assert!(build_supports_conpty(CONPTY_MIN_BUILD));
        assert!(build_supports_conpty(CONPTY_MIN_BUILD + 1));
    }

    #[test]
    fn virtual_terminal_processing_requires_windows_10_1511() {
        assert!(!build_supports_virtual_terminal_processing(
            WINDOWS_7_SP1_BUILD
        ));
        assert!(!build_supports_virtual_terminal_processing(10_240));
        assert!(build_supports_virtual_terminal_processing(
            VIRTUAL_TERMINAL_MIN_BUILD
        ));
    }

    #[test]
    fn windows_sandbox_requires_windows_10() {
        assert!(!build_supports_windows_sandbox(WINDOWS_7_SP1_BUILD));
        assert!(!build_supports_windows_sandbox(WINDOWS_8_BUILD));
        assert!(build_supports_windows_sandbox(WINDOWS_10_BUILD));
    }

    #[cfg(windows)]
    #[test]
    fn runtime_helpers_agree_with_detected_build() {
        let build = windows_build_number().expect("RtlGetVersion should succeed on Windows");
        assert!(build >= WINDOWS_7_RTM_BUILD);
        assert_eq!(is_windows_7(), build_is_windows_7(build));
        assert_eq!(is_windows_8_or_older(), build < WINDOWS_10_BUILD);
        assert_eq!(supports_conpty(), build_supports_conpty(build));
        assert_eq!(
            supports_virtual_terminal_processing(),
            build_supports_virtual_terminal_processing(build)
        );
        assert_eq!(
            supports_windows_sandbox(),
            build_supports_windows_sandbox(build)
        );
        assert_eq!(cached_build_number(), Some(build));
    }
}
