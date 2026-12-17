//! Minimal page loader for local files, `file://` and plain `http://` URLs.
//! HTTPS would need a TLS stack; it is reported as unsupported instead.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use url::Url;

const MAX_BODY: u64 = 16 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Debug, Clone)]
pub struct Resource {
    pub url: Url,
    pub body: String,
}

/// Resolve user input (path, `file://`, `http://`) into a URL.
pub fn resolve_input(input: &str, base: Option<&Url>) -> Result<Url, String> {
    if let Ok(url) = Url::parse(input)
        && matches!(url.scheme(), "http" | "https" | "file")
    {
        return Ok(url);
    }
    if let Some(base) = base
        && !Path::new(input).exists()
        && let Ok(url) = base.join(input)
    {
        return Ok(url);
    }
    let path = PathBuf::from(input);
    let absolute = std::path::absolute(&path).map_err(|e| format!("{input}: {e}"))?;
    Url::from_file_path(&absolute).map_err(|()| format!("cannot convert {input} to a file URL"))
}

pub fn load(url: &Url) -> Result<Resource, String> {
    let mut current = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        match current.scheme() {
            "file" => {
                let path = current
                    .to_file_path()
                    .map_err(|()| format!("invalid file URL {current}"))?;
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                return Ok(Resource {
                    url: current,
                    body: String::from_utf8_lossy(&bytes).into_owned(),
                });
            }
            "http" => match http_get(&current)? {
                HttpResult::Body(body) => return Ok(Resource { url: current, body }),
                HttpResult::Redirect(location) => {
                    current = current
                        .join(&location)
                        .map_err(|e| format!("invalid redirect {location:?}: {e}"))?;
                }
            },
            "https" => {
                return Err(format!(
                    "{current}: HTTPS is not supported by this lightweight build (no TLS stack is linked); use http:// or a local file"
                ));
            }
            other => return Err(format!("unsupported URL scheme '{other}'")),
        }
    }
    Err("too many redirects".into())
}

enum HttpResult {
    Body(String),
    Redirect(String),
}

fn http_get(url: &Url) -> Result<HttpResult, String> {
    let host = url
        .host_str()
        .ok_or_else(|| format!("{url}: missing host"))?;
    let port = url.port().unwrap_or(80);
    let connect_host = host.trim_start_matches('[').trim_end_matches(']');
    let address = (connect_host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("cannot resolve {host}"))?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(15))
        .map_err(|e| format!("cannot connect to {host}:{port}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
    let mut target = url.path().to_owned();
    if target.is_empty() {
        target.push('/');
    }
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }
    let host_header = if port == 80 {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Mantle/0.1 (lightweight; Mantlescript)\r\nAccept: text/html, */*\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("write failed: {e}"))?;
    let mut raw = Vec::new();
    stream
        .take(MAX_BODY)
        .read_to_end(&mut raw)
        .map_err(|e| format!("read failed: {e}"))?;
    parse_response(&raw)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_response(raw: &[u8]) -> Result<HttpResult, String> {
    let split = find_bytes(raw, b"\r\n\r\n").ok_or("malformed HTTP response")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("malformed HTTP status line {status_line:?}"))?;
    let mut chunked = false;
    let mut location = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        } else if name == "location" {
            location = Some(value.to_owned());
        }
    }
    if (300..400).contains(&status)
        && let Some(location) = location
    {
        return Ok(HttpResult::Redirect(location));
    }
    if !(200..300).contains(&status) {
        return Err(format!("HTTP status {status_line}"));
    }
    let body = &raw[split + 4..];
    let bytes = if chunked {
        dechunk(body)?
    } else {
        body.to_vec()
    };
    Ok(HttpResult::Body(
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

fn dechunk(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let line_end = find_bytes(body, b"\r\n").ok_or("malformed chunked body")?;
        let size_text = String::from_utf8_lossy(&body[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "malformed chunk size")?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if body.len() < size {
            return Err("truncated chunked body".into());
        }
        out.extend_from_slice(&body[..size]);
        body = &body[(size + 2).min(body.len())..];
    }
}
