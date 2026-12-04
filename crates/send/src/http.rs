//! Just enough HTTP/1.1 for the LocalSend API: one request at a time per connection,
//! bodies with Content-Length or chunked encoding, JSON replies.

use std::io::{self, BufRead, Read, Write};

pub struct Req {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn q(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn chunked(&self) -> bool {
        self.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    }

    fn length(&self) -> u64 {
        self.header("content-length").and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    }
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                Ok(v) => {
                    out.push(v);
                    i += 3;
                    continue;
                }
                Err(_) => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn line<R: BufRead>(r: &mut R) -> io::Result<Option<String>> {
    let mut s = String::new();
    // a header line longer than 16 KiB is not a LocalSend client
    if r.take(16 * 1024).read_line(&mut s)? == 0 {
        return Ok(None);
    }
    Ok(Some(s.trim_end_matches(['\r', '\n']).to_string()))
}

/// The request line and headers; None at the end of the connection.
pub fn read_head<R: BufRead>(r: &mut R) -> io::Result<Option<Req>> {
    let Some(first) = line(r)? else {
        return Ok(None);
    };
    if first.is_empty() {
        return read_head(r);
    }
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/");
    let (path, qs) = target.split_once('?').unwrap_or((target, ""));
    let query = qs.split('&').filter(|p| !p.is_empty()).map(|p| {
        let (k, v) = p.split_once('=').unwrap_or((p, ""));
        (decode(k), decode(v))
    });
    let mut headers = vec![];
    for _ in 0..100 {
        let Some(l) = line(r)? else { break };
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok(Some(Req { method, path: path.to_string(), query: query.collect(), headers }))
}

/// Stream the body into `w`, calling `progress(bytes so far)` now and then. Returns the size.
pub fn copy_body<R: BufRead, W: Write>(r: &mut R, req: &Req, w: &mut W, mut progress: impl FnMut(u64)) -> io::Result<u64> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    let mut pump = |r: &mut R, w: &mut W, mut left: u64, total: &mut u64| -> io::Result<()> {
        while left > 0 {
            let want = left.min(buf.len() as u64) as usize;
            let n = r.read(&mut buf[..want])?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "connection closed mid-file"));
            }
            w.write_all(&buf[..n])?;
            left -= n as u64;
            *total += n as u64;
            progress(*total);
        }
        Ok(())
    };
    if req.chunked() {
        loop {
            let size_line = line(r)?.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "eof in chunk"))?;
            let size = u64::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk size"))?;
            if size == 0 {
                // trailers until the blank line
                while let Some(l) = line(r)? {
                    if l.is_empty() {
                        break;
                    }
                }
                break;
            }
            pump(r, w, size, &mut total)?;
            line(r)?; // CRLF after the chunk
        }
    } else {
        pump(r, w, req.length(), &mut total)?;
    }
    Ok(total)
}

/// A small body (JSON), at most `limit` bytes.
pub fn read_body<R: BufRead>(r: &mut R, req: &Req, limit: u64) -> io::Result<Vec<u8>> {
    struct Capped(Vec<u8>, u64);
    impl Write for Capped {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.0.len() as u64 + b.len() as u64 > self.1 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "body too large"));
            }
            self.0.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut c = Capped(vec![], limit);
    copy_body(r, req, &mut c, |_| {})?;
    Ok(c.0)
}

pub fn respond<W: Write>(w: &mut W, code: u16, json: Option<&str>) -> io::Result<()> {
    let reason = match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let body = json.unwrap_or("");
    let ct = if json.is_some() { "Content-Type: application/json\r\n" } else { "" };
    write!(w, "HTTP/1.1 {code} {reason}\r\n{ct}Content-Length: {}\r\n\r\n{body}", body.len())?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_requests_and_bodies() {
        let raw = b"POST /api/localsend/v2/upload?sessionId=s1&fileId=f%201&token=t HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhelloPOST /next HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
        let mut r = std::io::BufReader::new(&raw[..]);
        let req = read_head(&mut r).unwrap().unwrap();
        assert_eq!(req.path, "/api/localsend/v2/upload");
        assert_eq!(req.q("fileId"), Some("f 1"));
        let mut out = vec![];
        assert_eq!(copy_body(&mut r, &req, &mut out, |_| {}).unwrap(), 5);
        assert_eq!(out, b"hello");
        let req = read_head(&mut r).unwrap().unwrap();
        assert_eq!(read_body(&mut r, &req, 100).unwrap(), b"abcde");
        assert!(read_head(&mut r).unwrap().is_none());
    }
}
