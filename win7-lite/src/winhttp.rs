//! Tiny synchronous HTTP/HTTPS POST client built on WinHTTP (winhttp.dll).
//!
//! WinHTTP ships with Windows 7 SP1 and later, supports HTTPS (TLS 1.2 once
//! enabled on the machine), system proxy settings and does not depend on any
//! Windows 10-only API, so it is the transport used by `codex-win7-lite`.

#![allow(clippy::upper_case_acronyms)]

pub struct ParsedUrl {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Parse an `http://` or `https://` URL into the parts WinHTTP needs.
pub fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    let (scheme, rest) = if let Some(rest) = url.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        ("http", rest)
    } else {
        return Err(format!(
            "unsupported URL `{url}`: expected http:// or https://"
        ));
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(format!("URL has no host: {url}"));
    }

    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        // IPv6 literal: [::1]:443
        let end = after_bracket
            .find(']')
            .ok_or_else(|| format!("invalid IPv6 host in URL: {url}"))?;
        let host = &after_bracket[..end];
        let tail = &after_bracket[end + 1..];
        let port = if let Some(port) = tail.strip_prefix(':') {
            port.parse::<u16>()
                .map_err(|_| format!("invalid port in URL: {url}"))?
        } else if tail.is_empty() {
            default_port
        } else {
            return Err(format!("invalid URL authority: {url}"));
        };
        (host.to_string(), port)
    } else if let Some(index) = authority.rfind(':') {
        let port = authority[index + 1..]
            .parse::<u16>()
            .map_err(|_| format!("invalid port in URL: {url}"))?;
        (authority[..index].to_string(), port)
    } else {
        (authority.to_string(), default_port)
    };

    Ok(ParsedUrl {
        secure: scheme == "https",
        host,
        port,
        path: path.to_string(),
    })
}

#[cfg(windows)]
mod imp {
    use super::parse_url;
    use super::ParsedUrl;
    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    type HINTERNET = *mut c_void;
    type BOOL = i32;
    type DWORD = u32;

    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: DWORD = 0;
    const WINHTTP_FLAG_SECURE: DWORD = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: DWORD = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: DWORD = 0x2000_0000;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            pszAgentW: *const u16,
            dwAccessType: DWORD,
            pszProxyW: *const u16,
            pszProxyBypassW: *const u16,
            dwFlags: DWORD,
        ) -> HINTERNET;
        fn WinHttpConnect(
            hSession: HINTERNET,
            pszServerName: *const u16,
            nServerPort: u16,
            dwReserved: DWORD,
        ) -> HINTERNET;
        fn WinHttpOpenRequest(
            hConnect: HINTERNET,
            pwszVerb: *const u16,
            pwszObjectName: *const u16,
            pwszVersion: *const u16,
            pwszReferrer: *const u16,
            ppwszAcceptTypes: *const *const u16,
            dwFlags: DWORD,
        ) -> HINTERNET;
        fn WinHttpSendRequest(
            hRequest: HINTERNET,
            lpszHeaders: *const u16,
            dwHeadersLength: DWORD,
            lpOptional: *const c_void,
            dwOptionalLength: DWORD,
            dwTotalLength: DWORD,
            dwContext: usize,
        ) -> BOOL;
        fn WinHttpReceiveResponse(hRequest: HINTERNET, lpReserved: *mut c_void) -> BOOL;
        fn WinHttpQueryHeaders(
            hRequest: HINTERNET,
            dwInfoLevel: DWORD,
            pwszName: *const u16,
            lpBuffer: *mut c_void,
            lpdwBufferLength: *mut DWORD,
            lpdwIndex: *mut DWORD,
        ) -> BOOL;
        fn WinHttpReadData(
            hRequest: HINTERNET,
            lpBuffer: *mut c_void,
            dwNumberOfBytesToRead: DWORD,
            lpdwNumberOfBytesRead: *mut DWORD,
        ) -> BOOL;
        fn WinHttpSetTimeouts(
            hInternet: HINTERNET,
            nResolveTimeout: i32,
            nConnectTimeout: i32,
            nSendTimeout: i32,
            nReceiveTimeout: i32,
        ) -> BOOL;
        fn WinHttpCloseHandle(hInternet: HINTERNET) -> BOOL;
    }

    struct Handle(HINTERNET);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<u16>>()
    }

    /// POST `body` (UTF-8) to `url` and return `(status_code, response_body)`.
    pub fn post_json(
        url: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<(u16, String), String> {
        let parsed: ParsedUrl = parse_url(url)?;

        let agent = wide("codex-win7-lite/0.1");
        // WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY (4) is Windows 8.1+; use the
        // default (IE/system proxy) mode that Windows 7 supports.
        let session = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        };
        if session.is_null() {
            return Err(format!(
                "WinHttpOpen failed: {}",
                io::Error::last_os_error()
            ));
        }
        let session = Handle(session);
        unsafe {
            WinHttpSetTimeouts(session.0, 30_000, 30_000, 60_000, 300_000);
        }

        let host = wide(&parsed.host);
        let connect = unsafe { WinHttpConnect(session.0, host.as_ptr(), parsed.port, 0) };
        if connect.is_null() {
            return Err(format!(
                "WinHttpConnect failed: {}",
                io::Error::last_os_error()
            ));
        }
        let connect = Handle(connect);

        let verb = wide("POST");
        let path = wide(&parsed.path);
        let flags = if parsed.secure {
            WINHTTP_FLAG_SECURE
        } else {
            0
        };
        let request = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                flags,
            )
        };
        if request.is_null() {
            return Err(format!(
                "WinHttpOpenRequest failed: {}",
                io::Error::last_os_error()
            ));
        }
        let request = Handle(request);

        let headers_text: String = headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect();
        let headers_wide = wide(&headers_text);
        let body_bytes = body.as_bytes();
        let body_len =
            u32::try_from(body_bytes.len()).map_err(|_| "request body is too large".to_string())?;

        // SAFETY: all buffers are valid for the duration of the call; the
        // WinHTTP handles are owned by the `Handle` guards above.
        let sent = unsafe {
            WinHttpSendRequest(
                request.0,
                headers_wide.as_ptr(),
                u32::MAX, // headers are NUL-terminated
                body_bytes.as_ptr().cast::<c_void>(),
                body_len,
                body_len,
                0,
            )
        };
        if sent == 0 {
            return Err(format!(
                "WinHttpSendRequest failed: {}",
                io::Error::last_os_error()
            ));
        }

        let received = unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) };
        if received == 0 {
            return Err(format!(
                "WinHttpReceiveResponse failed: {}",
                io::Error::last_os_error()
            ));
        }

        let mut status: DWORD = 0;
        let mut status_len = std::mem::size_of::<DWORD>() as DWORD;
        let mut index: DWORD = 0;
        let queried = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut status as *mut DWORD).cast::<c_void>(),
                &mut status_len,
                &mut index,
            )
        };
        if queried == 0 {
            return Err(format!(
                "WinHttpQueryHeaders failed: {}",
                io::Error::last_os_error()
            ));
        }

        let mut response = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let mut read: DWORD = 0;
            let ok = unsafe {
                WinHttpReadData(
                    request.0,
                    buffer.as_mut_ptr().cast::<c_void>(),
                    buffer.len() as DWORD,
                    &mut read,
                )
            };
            if ok == 0 {
                return Err(format!(
                    "WinHttpReadData failed: {}",
                    io::Error::last_os_error()
                ));
            }
            if read == 0 {
                break;
            }
            response.extend_from_slice(&buffer[..read as usize]);
            if response.len() > 8 * 1024 * 1024 {
                return Err("API response exceeds 8 MiB".to_string());
            }
        }

        let status = u16::try_from(status).map_err(|_| format!("invalid HTTP status {status}"))?;
        Ok((status, String::from_utf8_lossy(&response).into_owned()))
    }
}

#[cfg(windows)]
pub use imp::post_json;

#[cfg(not(windows))]
pub fn post_json(
    _url: &str,
    _headers: &[(String, String)],
    _body: &str,
) -> Result<(u16, String), String> {
    Err(format!(
        "HTTP transport is only implemented on Windows (url: {_url}, parsed: {})",
        parse_url(_url).map(|url| url.host).unwrap_or_default()
    ))
}

#[cfg(test)]
mod tests {
    use super::parse_url;

    #[test]
    fn parses_https_with_default_port() {
        let url = parse_url("https://api.openai.com/v1/chat/completions").unwrap();
        assert!(url.secure);
        assert_eq!(url.host, "api.openai.com");
        assert_eq!(url.port, 443);
        assert_eq!(url.path, "/v1/chat/completions");
    }

    #[test]
    fn parses_http_with_custom_port() {
        let url = parse_url("http://127.0.0.1:18089/v1/chat/completions").unwrap();
        assert!(!url.secure);
        assert_eq!(url.host, "127.0.0.1");
        assert_eq!(url.port, 18089);
        assert_eq!(url.path, "/v1/chat/completions");
    }

    #[test]
    fn parses_ipv6_literal() {
        let url = parse_url("http://[::1]:8080/v1").unwrap();
        assert_eq!(url.host, "::1");
        assert_eq!(url.port, 8080);
        assert_eq!(url.path, "/v1");
    }

    #[test]
    fn rejects_unsupported_scheme() {
        assert!(parse_url("ftp://example.com").is_err());
        assert!(parse_url("api.openai.com/v1").is_err());
    }
}
