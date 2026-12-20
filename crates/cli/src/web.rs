//! Opening a profile in the Firefox Profiler's web page, as samply does: the
//! profile is served from this computer, only to the page, which fetches it
//! from an address that it is given. Nothing is uploaded unless the user
//! chooses to from the page.

use anyhow::{Context, Result};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

/// The page, which may fetch profiles.
pub const ORIGIN: &str = "https://profiler.firefox.com";

/// Text that can't be guessed, as other pages could ask for the profile too.
fn token() -> String {
    let random = |n: u64| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(n);
        hasher.finish()
    };
    format!("{:016x}{:016x}", random(1), random(2))
}

/// `text` as JavaScript's encodeURIComponent writes it.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(byte as char),
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A server of `profile`, as JSON, on a port of this computer that no other
/// can reach.
pub struct Server {
    listener: TcpListener,
    path: String,
    profile: Vec<u8>,
}

impl Server {
    pub fn new(profile: Vec<u8>) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").context("can't serve the profile")?;
        Ok(Server { listener, path: format!("/{}/profile.json", token()), profile })
    }

    /// Where the profile is.
    pub fn url(&self) -> Result<String> {
        Ok(format!("http://{}{}", self.listener.local_addr()?, self.path))
    }

    /// The page that shows the profile.
    pub fn page(&self) -> Result<String> {
        Ok(format!("{ORIGIN}/from-url/{}/", encode(&self.url()?)))
    }

    /// Answer `count` requests, or all if `None`, and return how many times
    /// the profile was sent.
    pub fn serve(&self, count: Option<usize>) -> Result<usize> {
        let mut sent = 0;
        let mut incoming = self.listener.incoming();
        for _ in 0..count.unwrap_or(usize::MAX) {
            let Some(stream) = incoming.next() else { break };
            // A request that goes wrong is that of the client.
            if let Ok(true) = stream.map_err(anyhow::Error::from).and_then(|s| self.answer(s)) {
                sent += 1;
            }
        }
        Ok(sent)
    }

    /// Answer one request, and say if it got the profile.
    fn answer(&self, stream: TcpStream) -> Result<bool> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut first = String::new();
        reader.read_line(&mut first)?;
        // The headers don't matter.
        let mut line = String::new();
        while reader.read_line(&mut line)? > 2 {
            line.clear();
        }
        let mut words = first.split_whitespace();
        let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        let cors = format!(
            "Access-Control-Allow-Origin: {ORIGIN}\r\n\
             Access-Control-Allow-Methods: GET\r\n\
             Access-Control-Allow-Private-Network: true\r\n\
             Vary: Origin\r\n"
        );
        let mut stream = stream;
        let found = path == self.path;
        match method {
            "GET" if found => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\n{cors}Content-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    self.profile.len()
                );
                stream.write_all(head.as_bytes())?;
                stream.write_all(&self.profile)?;
            }
            // Browsers ask first if pages may fetch from this computer.
            "OPTIONS" if found => {
                let head = format!("HTTP/1.1 204 No Content\r\n{cors}Connection: close\r\n\r\n");
                stream.write_all(head.as_bytes())?;
            }
            _ => {
                let head =
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                stream.write_all(head.as_bytes())?;
            }
        }
        stream.flush()?;
        Ok(method == "GET" && found)
    }
}

/// Open `url` in the browser of the user.
pub fn open_browser(url: &str) -> Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    } else {
        std::process::Command::new("xdg-open")
    };
    let status = command.arg(url).status().context("can't open a browser")?;
    anyhow::ensure!(status.success(), "the browser didn't open");
    Ok(())
}
