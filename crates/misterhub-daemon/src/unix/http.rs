//! Plain HTTP(S) requests through the system's own `curl`, which macOS and Linux desktops have,
//! follows the system's proxy settings and needs nothing shipped with MisterHUB.
//!
//! The address, headers and body go to curl on its standard input (`--config -`), never on its
//! command line, where other users of the computer could read a token in them.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, bail};

/// Text bodies larger than this are refused.
const MAX_BODY: usize = 4 << 20;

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

/// The host part of `url`, for messages.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// A value for curl's config file: in double quotes, with `\` and `"` escaped and line breaks
/// written as `\n` and `\r`.
fn quote(s: &str) -> String {
    let mut q = String::with_capacity(s.len() + 2);
    q.push('"');
    for c in s.chars() {
        match c {
            '\\' => q.push_str("\\\\"),
            '"' => q.push_str("\\\""),
            '\n' => q.push_str("\\n"),
            '\r' => q.push_str("\\r"),
            '\t' => q.push_str("\\t"),
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

/// What curl is told for a request.
fn config(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> String {
    let mut c = format!("url = {}\nrequest = {}\n", quote(url), quote(method));
    for (k, v) in headers {
        c.push_str(&format!("header = {}\n", quote(&format!("{k}: {v}"))));
    }
    if let Some(b) = body {
        c.push_str(&format!(
            "data-binary = {}\n",
            quote(&String::from_utf8_lossy(b))
        ));
    }
    c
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
    let secs = timeout.as_secs().max(1).to_string();
    let signs_in = (headers.iter()).any(|(k, _)| k.eq_ignore_ascii_case("Authorization"));
    let follow = (!signs_in && body.is_none()).then_some("--location");
    let mut child = Command::new("curl")
        .args(follow)
        .args([
            "--silent",
            "--show-error",
            "--proto",
            "=http,https",
            "--max-time",
            &secs,
            "--max-filesize",
            &max.to_string(),
            "--user-agent",
            "MisterHUB",
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running curl")?;
    if let Some(mut input) = child.stdin.take() {
        input
            .write_all(config(method, url, headers, body).as_bytes())
            .context("talking to curl")?;
    }
    // Read no more than `max` (and the status line): --max-filesize can't stop an answer that
    // doesn't say its size.
    let mut body = Vec::new();
    if let Some(out) = child.stdout.take() {
        out.take(max as u64 + 16)
            .read_to_end(&mut body)
            .context("reading curl's answer")?;
    }
    if body.len() > max + 15 {
        let _ = child.kill();
        let _ = child.wait();
        bail!("{} sent more than expected", host_of(url));
    }
    let out = child.wait_with_output().context("waiting for curl")?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        bail!(
            "{}: {}",
            host_of(url),
            said.trim().trim_start_matches("curl: ")
        );
    }
    let at = body
        .iter()
        .rposition(|&b| b == b'\n')
        .context("curl gave no status")?;
    let status: u32 = std::str::from_utf8(&body[at + 1..])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .context("curl gave no status")?;
    body.truncate(at);
    if body.len() > max {
        bail!("{} sent more than expected", host_of(url));
    }
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_for_messages() {
        assert_eq!(host_of("https://a.b:8123/api/x?y"), "a.b:8123");
        assert_eq!(host_of("plain"), "plain");
    }

    #[test]
    fn curl_is_told_everything_on_one_line_each() {
        let c = config(
            "POST",
            "http://h/x",
            &[("Authorization", "Bearer t\"k")],
            Some(b"{\"a\":\"b\\\\c\"}\n"),
        );
        assert_eq!(
            c,
            "url = \"http://h/x\"\nrequest = \"POST\"\nheader = \"Authorization: Bearer t\\\"k\"\ndata-binary = \"{\\\"a\\\":\\\"b\\\\\\\\c\\\"}\\n\"\n"
        );
    }
}
