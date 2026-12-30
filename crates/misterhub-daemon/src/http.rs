//! Plain HTTP(S) requests through Windows' own WinHTTP, which follows the system's proxy settings
//! and needs nothing shipped with MisterHUB.

use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use windows::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR, w};

/// Text bodies larger than this are refused.
const MAX_BODY: usize = 4 << 20;

/// A WinHTTP handle, closed when dropped.
struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(h: *mut core::ffi::c_void, what: &str) -> anyhow::Result<Self> {
        if h.is_null() {
            Err(anyhow!("{what}: {}", windows::core::Error::from_thread()))
        } else {
            Ok(Self(h))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// GET `url` and return its body as text. Anything but a 200 answer is an error.
pub fn get(url: &str, timeout: Duration) -> anyhow::Result<String> {
    String::from_utf8(get_bytes(url, timeout, MAX_BODY)?).context("the answer isn't text")
}

/// GET `url` and return its body, refusing one over `max` bytes. Anything but a 200 answer is
/// an error.
pub fn get_bytes(url: &str, timeout: Duration, max: usize) -> anyhow::Result<Vec<u8>> {
    let (status, body) = request("GET", url, &[], None, timeout, max)?;
    if status != 200 {
        bail!("{} answered {status}", host_of(url));
    }
    Ok(body)
}

/// Whether `headers` sign someone in.
fn has_secret(headers: &[(&str, &str)]) -> bool {
    (headers.iter()).any(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
}

/// The host part of `url`, for messages.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// Send `method` to `url` with `headers` (`("Authorization", "Bearer x")`) and `body`, and
/// return the answer's status and body, refusing a body over `max` bytes. One that signs in or
/// sends something is never passed on to another address: that answer comes back as it is.
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
    max: usize,
) -> anyhow::Result<(u32, Vec<u8>)> {
    let wide: Vec<u16> = url.encode_utf16().collect();
    let mut parts = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        // -1 asks for each part to be pointed out within the URL.
        dwHostNameLength: u32::MAX,
        dwUrlPathLength: u32::MAX,
        dwExtraInfoLength: u32::MAX,
        dwSchemeLength: u32::MAX,
        ..Default::default()
    };
    unsafe { WinHttpCrackUrl(&wide, 0, &mut parts) }.with_context(|| format!("reading {url}"))?;
    let slice = |p: windows::core::PWSTR, n: u32| unsafe {
        String::from_utf16_lossy(std::slice::from_raw_parts(p.0, n as usize))
    };
    let host_name = slice(parts.lpszHostName, parts.dwHostNameLength);
    let host = HSTRING::from(host_name.as_str());
    let path = HSTRING::from(
        slice(parts.lpszUrlPath, parts.dwUrlPathLength)
            + &slice(parts.lpszExtraInfo, parts.dwExtraInfoLength),
    );
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe {
        let session = Handle::new(
            WinHttpOpen(
                w!("MisterHUB"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "starting WinHTTP",
        )?;
        WinHttpSetTimeouts(session.0, ms, ms, ms, ms)?;
        let connection = Handle::new(
            WinHttpConnect(session.0, &host, parts.nPort, 0),
            "connecting",
        )?;
        let flags = if parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let verb = HSTRING::from(method);
        let request = Handle::new(
            WinHttpOpenRequest(
                connection.0,
                &verb,
                &path,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ),
            "opening the request",
        )?;
        // What's a secret for this host is none of another's business.
        if has_secret(headers) || body.is_some() {
            WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()),
            )
            .context("refusing to be sent elsewhere")?;
        }
        let extra: String = headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}\r\n"))
            .collect();
        let extra: Vec<u16> = extra.encode_utf16().collect();
        let len = body.map_or(0, |b| b.len() as u32);
        WinHttpSendRequest(
            request.0,
            (!extra.is_empty()).then_some(extra.as_slice()),
            body.map(|b| b.as_ptr().cast()),
            len,
            len,
            0,
        )
        .context("sending the request")?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).context("waiting for an answer")?;
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut len,
            std::ptr::null_mut(),
        )?;
        let mut body = Vec::new();
        loop {
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut available)?;
            if available == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + available as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                body[start..].as_mut_ptr().cast(),
                available,
                &mut read,
            )?;
            body.truncate(start + read as usize);
            if body.len() > max {
                bail!("{host_name} sent more than expected");
            }
        }
        Ok((status, body))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::time::Duration;

    #[test]
    fn a_secret_isnt_passed_on_to_another_address() {
        // Answers each caller with what `say` makes of the port.
        let serve = |say: fn(u16) -> String, to: u16| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            std::thread::spawn(move || {
                for mut s in l.incoming().flatten() {
                    let _ = s.read(&mut [0; 4096]);
                    let _ = s.write_all(say(to).as_bytes());
                }
            });
            port
        };
        let there =
            |_| "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi".into();
        let sends = |to| {
            format!(
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{to}/\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
        };
        let url = format!("http://127.0.0.1:{}/", serve(sends, serve(there, 0)));
        let ask = |method, headers: &[_], body| {
            let limit = Duration::from_secs(10);
            let got = super::request(method, &url, headers, body, limit, 100);
            got.unwrap().0
        };
        assert_eq!(ask("GET", &[], None), 200);
        assert_eq!(ask("GET", &[("authorization", "Bearer x")], None), 302);
        assert_eq!(ask("POST", &[], Some(b"x")), 302);
    }

    #[test]
    fn hosts_for_messages() {
        assert_eq!(super::host_of("https://a.b:8123/api/x?y"), "a.b:8123");
        assert_eq!(super::host_of("plain"), "plain");
    }
}
