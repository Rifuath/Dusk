//! greetd IPC: 4-byte native-endian length + JSON, over $GREETD_SOCK.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

#[derive(Serialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    CreateSession { username: String },
    PostAuthMessageResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error { error_type: String, description: String },
    AuthMessage { auth_message_type: AuthKind, auth_message: String },
}

#[derive(Deserialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    Visible,
    Secret,
    Info,
    Error,
}

pub struct Greetd<S: Read + Write = UnixStream> {
    s: S,
}

impl Greetd<UnixStream> {
    pub fn connect() -> io::Result<Self> {
        let path = std::env::var("GREETD_SOCK").map_err(|_| io::Error::new(io::ErrorKind::NotFound, "GREETD_SOCK not set (not started by greetd?)"))?;
        Ok(Greetd { s: UnixStream::connect(path)? })
    }
}

impl<S: Read + Write> Greetd<S> {
    #[cfg(test)]
    pub fn from(s: S) -> Self {
        Greetd { s }
    }

    pub fn send(&mut self, r: &Request) -> io::Result<Response> {
        let body = serde_json::to_vec(r)?;
        self.s.write_all(&(body.len() as u32).to_ne_bytes())?;
        self.s.write_all(&body)?;
        self.s.flush()?;
        let mut len = [0u8; 4];
        self.s.read_exact(&mut len)?;
        let mut buf = vec![0u8; u32::from_ne_bytes(len) as usize];
        self.s.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_format() {
        let j = serde_json::to_string(&Request::CreateSession { username: "a".into() }).unwrap();
        assert_eq!(j, r#"{"type":"create_session","username":"a"}"#);
        let j = serde_json::to_string(&Request::PostAuthMessageResponse { response: None }).unwrap();
        assert_eq!(j, r#"{"type":"post_auth_message_response","response":null}"#);
        let r: Response = serde_json::from_str(r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#).unwrap();
        assert_eq!(r, Response::AuthMessage { auth_message_type: AuthKind::Secret, auth_message: "Password: ".into() });
    }

    #[test]
    fn roundtrip_over_socket() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || {
            let mut len = [0u8; 4];
            b.read_exact(&mut len).unwrap();
            let mut buf = vec![0u8; u32::from_ne_bytes(len) as usize];
            b.read_exact(&mut buf).unwrap();
            assert!(String::from_utf8(buf).unwrap().contains("create_session"));
            let reply = br#"{"type":"success"}"#;
            b.write_all(&(reply.len() as u32).to_ne_bytes()).unwrap();
            b.write_all(reply).unwrap();
        });
        let mut g = Greetd::from(a);
        assert_eq!(g.send(&Request::CreateSession { username: "x".into() }).unwrap(), Response::Success);
        t.join().unwrap();
    }
}
