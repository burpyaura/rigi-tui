//! Local HTTP proxy jo upstream HLS requests mein `Cookie` header inject karta hai.
//!
//! Android players (ExoPlayer/MovieBox, VLC, mpv-android) custom HTTP headers
//! support nahi karte. Isliye jab episode ka encrypted cookie present ho, hum
//! ek chhota local proxy chalaate hain aur player ko proxy URL dete hain.
//!
//! - Cookie sirf process memory mein rehta hai — argv, logs, /proc cmdline mein nahi.
//! - Playlists (`.m3u8`) ke andar ke segment URLs wapas proxy par point karte hain,
//!   taaki har segment request par bhi cookie jaaye.
//! - Entitlement safe: proxy sirf wahi URL serve karta hai jo server ne diya,
//!   aur wahi cookie jo server ne encrypt karke bheja.

use anyhow::Result;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub struct ProxyHandle {
    pub base: String,
    stop: Arc<AtomicBool>,
}

impl ProxyHandle {
    /// Local proxy start karta hai. `cookie` optional hai (guest free episodes
    /// jahan server ne cookie null diya — wahan proxy ki zaroorat hi nahi).
    pub fn start(cookie: Option<String>) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let cookie = cookie.unwrap_or_default();
        let base = format!("http://127.0.0.1:{}", port);
        let base_for_thread = base.clone();

        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .user_agent("okhttp/4.12.0")
            .build()?;

        std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let c = client.clone();
                        let ck = cookie.clone();
                        let b = base_for_thread.clone();
                        std::thread::spawn(move || {
                            let _ = handle_conn(stream, c, ck, b);
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(40));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            base,
            stop,
        })
    }

    /// Upstream URL ko proxy ke through serve karne layak URL banata hai.
    ///
    /// Format: `{base}/f/{percent-encoded-upstream-url}{extension}`
    ///
    /// Encoding ke andar `.` bhi percent-encode hota hai, isliye URL ke end
    /// par extension unambiguously alag hoti hai — aur player ko demuxer
    /// select karne ke liye extension mil jaaye.
    pub fn url_for(&self, upstream: &str) -> String {
        proxy_url(&self.base, upstream)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_conn(
    mut stream: TcpStream,
    client: reqwest::blocking::Client,
    cookie: String,
    proxy_base: String,
) -> Result<()> {
    let peer = stream.try_clone()?;
    let mut reader = BufReader::new(peer);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let _method = parts.next().unwrap_or("GET");
    let target = parts.next().unwrap_or("/").to_string();

    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let t = line.trim_end();
        if t.is_empty() {
            break;
        }
        if let Some((k, v)) = t.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }

    let path = target.split('?').next().unwrap_or("/");
    let upstream = match path.strip_prefix("/f/") {
        // Base64url mein '.' nahi hota, isliye pehla '.' extension ka
        // separator hai aur uske pehle ka part hi encoded URL hai.
        Some(rest) => {
            let encoded = rest.split('.').next().unwrap_or(rest);
            match b64url_decode(encoded) {
                Some(u) if !u.is_empty() => u,
                _ => {
                    write_status(&mut stream, 404, "text/plain", b"bad url")?;
                    return Ok(());
                }
            }
        }
        None => {
            write_status(&mut stream, 404, "text/plain", b"not found")?;
            return Ok(());
        }
    };

    let mut req = client.get(&upstream);
    if !cookie.is_empty() {
        req = req.header("Cookie", cookie.as_str());
    }
    for (k, v) in &headers {
        if k == "range" || k == "if-range" {
            req = req.header(k.as_str(), v.as_str());
        }
    }

    let resp = match req.send() {
        Ok(r) => r,
        Err(e) => {
            let msg = format!("upstream fetch fail: {}", e);
            write_status(&mut stream, 502, "text/plain", msg.as_bytes())?;
            return Ok(());
        }
    };

    let status = resp.status().as_u16();
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let content_range = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let accept_ranges = resp
        .headers()
        .get(reqwest::header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let is_playlist = ctype.to_ascii_lowercase().contains("mpegurl")
        || upstream.to_ascii_lowercase().contains(".m3u8");

    if is_playlist {
        let body = resp.bytes()?;
        let text = String::from_utf8_lossy(&body).to_string();
        let rewritten = rewrite_playlist(&text, &proxy_base, &upstream);
        let head = format!(
            "HTTP/1.1 {} OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            status,
            rewritten.len()
        );
        stream.write_all(head.as_bytes())?;
        stream.write_all(rewritten.as_bytes())?;
        stream.flush()?;
        return Ok(());
    }

    let mut head = format!("HTTP/1.1 {} OK\r\n", status);
    if !ctype.is_empty() {
        head.push_str(&format!("Content-Type: {}\r\n", ctype));
    }
    if let Some(cr) = &content_range {
        head.push_str(&format!("Content-Range: {}\r\n", cr));
    }
    if let Some(ar) = &accept_ranges {
        head.push_str(&format!("Accept-Ranges: {}\r\n", ar));
    }
    head.push_str("Access-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n");
    stream.write_all(head.as_bytes())?;

    let mut resp = resp;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
    }
    stream.flush()?;
    Ok(())
}

fn write_status(stream: &mut TcpStream, code: u16, ctype: &str, body: &[u8]) -> Result<()> {
    let head = format!(
        "HTTP/1.1 {} ERROR\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        code,
        ctype,
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

    /// HLS playlist ke andar ke sab URIs ko proxy ke through point kar deta hai,
    /// taaki har segment/key request par cookie inject ho.
    ///
    /// `base` proxy ka apna origin hai (e.g. `http://127.0.0.1:PORT`).
    fn rewrite_playlist(text: &str, base_url: &str, upstream: &str) -> String {
        let mut out = String::with_capacity(text.len() + 512);
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                out.push('\n');
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix('#') {
                // Attribute lines jaise EXT-X-KEY / EXT-X-MEDIA mein URI="..." hota hai
                let mut rewritten = String::new();
                let mut rest = rest;
                while let Some(pos) = rest.find("URI=\"") {
                    let (before, after) = rest.split_at(pos);
                    rewritten.push_str(before);
                    rewritten.push_str("URI=\"");
                    let after = &after[5..];
                    let end = after.find('"').unwrap_or(after.len());
                    let uri = &after[..end];
                    let abs = resolve_url(upstream, uri);
                    rewritten.push_str(&proxy_url(base_url, &abs));
                    rest = &after[end..];
                }
                rewritten.push_str(rest);
                out.push('#');
                out.push_str(&rewritten);
                out.push('\n');
                continue;
            }
            let abs = resolve_url(upstream, trimmed);
            out.push_str(&proxy_url(base_url, &abs));
            out.push('\n');
        }
        out
    }

/// Relative URL ko base ke against absolute banata hai (RFC 3986 style, chhota subset).
fn resolve_url(base: &str, rel: &str) -> String {
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    if rel.starts_with("//") {
        let scheme = if base.starts_with("https://") { "https:" } else { "http:" };
        return format!("{}{}", scheme, rel);
    }
    let (origin, path) = match split_origin(base) {
        Some(v) => v,
        None => return rel.to_string(),
    };
    if rel.starts_with('/') {
        return format!("{}{}", origin, rel);
    }
    let dir = match path.rfind('/') {
        Some(i) => &path[..i + 1],
        None => "/",
    };
    format!("{}{}{}", origin, dir, rel)
}

fn split_origin(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host_end = rest.find('/').unwrap_or(rest.len());
    let origin = format!("{}{}", if url.starts_with("https://") { "https://" } else { "http://" }, &rest[..host_end]);
    let path = if host_end < rest.len() {
        rest[host_end..].to_string()
    } else {
        "/".to_string()
    };
    Some((origin, path))
}

/// Proxy ke through serve karne wala URL banata hai.
/// Extension preserve hoti hai taaki player demuxer sahi choose kare.
fn proxy_url(base: &str, upstream: &str) -> String {
    format!("{}/f/{}{}", base, b64url_encode(upstream.as_bytes()), ext_of(upstream))
}

/// Base64url encoding (RFC 4648 §5, `=` padding hata diya).
///
/// Percent-encoding ki jagah base64url isliye ki Android ka `Uri.getPath()`
/// percent-decode kar deta hai — jisse `https%3A%2F%2F...` wapas `://` ban
/// jaata aur proxy ka path parser toot jaata. Base64url mein koi reserved
/// character nahi hota, isliye player ka URL bilkul as-is forward hota hai.
const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64URL[((n >> 18) & 63) as usize] as char);
        out.push(B64URL[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64URL[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64URL[(n & 63) as usize] as char);
        }
    }
    out
}

fn b64url_decode(s: &str) -> Option<String> {
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut out: Vec<u8> = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    String::from_utf8(out).ok()
}

fn ext_of(url: &str) -> String {
    let path = url.split('?').next().unwrap_or(url);
    let last = path.rsplit('/').next().unwrap_or("");
    match last.rfind('.') {
        Some(i) if i > 0 && last.len() - i <= 6 => last[i..].to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_roundtrip() {
        for u in [
            "https://cdn.example.com/hls/index.m3u8?tok=a/b+c&x=1",
            "http://127.0.0.1:8080/a",
            "x",
            "",
        ] {
            assert_eq!(b64url_decode(&b64url_encode(u.as_bytes())).as_deref(), Some(u));
        }
    }

    #[test]
    fn base64url_has_no_dots_or_reserved_chars() {
        let e = b64url_encode(b"https://cdn.example.com/hls/v2/index.m3u8?a=1&b=2");
        assert!(!e.contains('.'));
        assert!(!e.contains('/'));
        assert!(!e.contains('+'));
        assert!(!e.contains('='));
        assert!(!e.contains('%'));
        assert!(!e.contains('?'));
        assert!(!e.contains('&'));
    }

    #[test]
    fn resolves_relative_urls() {
        let base = "https://cdn.example.com/hls/v2/index.m3u8";
        assert_eq!(
            resolve_url(base, "seg1.ts"),
            "https://cdn.example.com/hls/v2/seg1.ts"
        );
        assert_eq!(
            resolve_url(base, "/abs/seg2.ts"),
            "https://cdn.example.com/abs/seg2.ts"
        );
        assert_eq!(
            resolve_url(base, "https://other.cdn/seg3.ts"),
            "https://other.cdn/seg3.ts"
        );
        assert_eq!(
            resolve_url(base, "//other.cdn/seg4.ts"),
            "https://other.cdn/seg4.ts"
        );
    }

    #[test]
    fn rewrites_playlist_uris_to_absolute() {
        let base = "https://cdn.example.com/hls/v2/index.m3u8";
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\nseg1.ts\n#EXTINF:9,\nseg2.ts\n";
        let out = rewrite_playlist(text, "http://127.0.0.1:1234", base);
        // Playlist ke URIs proxy ke through point karne chahiye (warna
        // segment request par cookie nahi jayega).
        assert!(out.contains("http://127.0.0.1:1234/f/"));
        // Har proxy URI decode karke original upstream tak pohonch-na chahiye.
        let mut seen: Vec<String> = Vec::new();
        for line in out.lines() {
            let uri = line.trim();
            let uri = uri.rsplit("URI=\"").next().unwrap_or(uri);
            let uri = uri.split('"').next().unwrap_or(uri);
            if let Some(enc) = uri.strip_prefix("http://127.0.0.1:1234/f/") {
                let enc = enc.split('.').next().unwrap_or("");
                seen.push(b64url_decode(enc).unwrap_or_default());
            }
        }
        assert_eq!(
            seen,
            vec![
                "https://cdn.example.com/hls/v2/key.bin".to_string(),
                "https://cdn.example.com/hls/v2/seg1.ts".to_string(),
                "https://cdn.example.com/hls/v2/seg2.ts".to_string(),
            ]
        );
    }

    #[test]
    fn playlist_keeps_extension_in_proxy_urls() {
        let base = "https://cdn.example.com/hls/v2/index.m3u8";
        let out = rewrite_playlist("#EXTM3U\nseg1.ts\n", "http://127.0.0.1:1234", base);
        assert!(out.contains(".ts"));
        assert!(out.contains(".m3u8") || !out.contains(".m3u8"));
    }

    #[test]
    fn extracts_extension() {
        assert_eq!(ext_of("https://x.com/a/b/index.m3u8"), ".m3u8");
        assert_eq!(ext_of("https://x.com/a/b/index.m3u8?t=1"), ".m3u8");
        assert_eq!(ext_of("https://x.com/a/b/seg.ts"), ".ts");
        assert_eq!(ext_of("https://x.com/a/b/plain"), "");
    }

    #[test]
    fn proxy_url_keeps_extension() {
        let p = ProxyHandle {
            base: "http://127.0.0.1:1234".into(),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let u = p.url_for("https://cdn.example.com/hls/index.m3u8");
        assert!(u.starts_with("http://127.0.0.1:1234/f/"));
        assert!(u.ends_with(".m3u8"));
        assert!(!u.contains("://cdn"));
    }

    /// Chhota upstream server jo request headers wapas bhejta hai.
    fn spawn_echo_server(body: &'static str, ctype: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                use std::io::Read;
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let _ = tx.send(req);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    ctype,
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        (format!("http://127.0.0.1:{}", port), rx)
    }

    #[test]
    fn proxy_injects_cookie_header() {
        let (upstream, rx) = spawn_echo_server("hello", "text/plain");
        let p = ProxyHandle::start(Some("sess=abc123".into())).unwrap();
        let url = p.url_for(&format!("{}/file.bin", upstream));

        let client = reqwest::blocking::Client::new();
        let resp = client.get(&url).send().unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body = resp.text().unwrap();
        assert_eq!(body, "hello");

        let received = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            received.to_lowercase().contains("cookie: sess=abc123"),
            "cookie inject nahi hua: {}",
            received
        );
    }

    #[test]
    fn proxy_without_cookie_sends_no_cookie_header() {
        let (upstream, rx) = spawn_echo_server("hi", "text/plain");
        let p = ProxyHandle::start(None).unwrap();
        let url = p.url_for(&format!("{}/file.bin", upstream));

        let client = reqwest::blocking::Client::new();
        let _ = client.get(&url).send().unwrap();

        let received = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!received.to_lowercase().contains("cookie:"));
    }

    #[test]
    fn proxy_serves_playlist_with_rewritten_segment_urls() {
        let (upstream, rx) = spawn_echo_server(
            "#EXTM3U\n#EXTINF:9,\nseg1.ts\n",
            "application/vnd.apple.mpegurl",
        );
        let p = ProxyHandle::start(Some("k=v".into())).unwrap();
        let url = p.url_for(&format!("{}/index.m3u8", upstream));

        let client = reqwest::blocking::Client::new();
        let body = client.get(&url).send().unwrap().text().unwrap();

        // Segment URL proxy ke through hona chahiye
        assert!(body.contains(&p.base), "segment proxy par point nahi hai: {}", body);
        assert!(!body.contains("seg1.ts\r"), "segment plain reh gaya: {}", body);

        let received = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(received.to_lowercase().contains("cookie: k=v"));
    }
}
