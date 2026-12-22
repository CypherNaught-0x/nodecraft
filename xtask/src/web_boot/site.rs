//! A static file server for one folder, on a free port of this machine.

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The site is served below a folder, as a project page is: its links must be relative.
const FOLDER: &str = "/nodecraft/";
/// The longest request line and headers read.
const MAX_REQUEST: u64 = 64 * 1024;

pub struct Site {
    pub origin: String,
    pub url: String,
}

impl Site {
    /// Serves `dir` until the process ends.
    pub fn serve(dir: &Path) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("can't serve {}: {e}", dir.display());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let origin = format!("http://{}", listener.local_addr().map_err(failed)?);
        let dir = dir.to_owned();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let dir = dir.clone();
                // A browser that goes away mid-answer is no failure of the site.
                std::thread::spawn(move || answer(stream, &dir).ok());
            }
        });
        Ok(Self { url: format!("{origin}{FOLDER}"), origin })
    }
}

fn answer(stream: TcpStream, dir: &Path) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut lines = BufReader::new((&stream).take(MAX_REQUEST)).lines();
    let request = lines.next().transpose()?.unwrap_or_default();
    // The headers are read and left: closing on unread input can reset the connection.
    while lines.next().transpose()?.is_some_and(|line| !line.is_empty()) {}
    let (status, kind, body) = match file(&request, dir).and_then(|file| Some((content_type(&file), std::fs::read(&file).ok()?))) {
        Some((kind, body)) => ("200 OK", kind, body),
        None => ("404 Not Found", "text/plain", b"not found".to_vec()),
    };
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    let mut stream = &stream;
    stream.write_all(head.as_bytes())?;
    stream.write_all(&body)
}

/// The file a `GET /nodecraft/… HTTP/1.1` line asks for, never one outside `dir`.
pub fn file(request: &str, dir: &Path) -> Option<PathBuf> {
    let path = request.strip_prefix("GET ")?.split(' ').next()?;
    let path = path.split(['?', '#']).next()?.strip_prefix(FOLDER)?;
    let path = Path::new(if path.is_empty() { "index.html" } else { path });
    path.components().all(|part| matches!(part, Component::Normal(_))).then(|| dir.join(path))
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(std::ffi::OsStr::to_str) {
        Some("html") => "text/html",
        Some("js") => "text/javascript",
        // Anything else would be compiled only after the whole download, or not at all.
        Some("wasm") => "application/wasm",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}
