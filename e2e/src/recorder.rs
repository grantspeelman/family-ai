//! A recorder between a client and an HTTP/1.1 server, such as the registry
//! and the Fly mock. It passes every byte through unchanged and records each
//! call: its method, path, status and how long the server took, from the
//! moment the whole request head arrived to the last byte of the response.
//!
//! Each client connection gets its own connection to the server, and its
//! calls are relayed one at a time, which is how HTTP/1.1 clients without
//! pipelining, such as reqwest, use a connection.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::timing::Timing;

/// One relayed call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub method: String,
    /// The request target, such as `/v1/apps/acct-1/machines`.
    pub path: String,
    pub status: u16,
    /// From the whole request head arriving to the last byte of the response.
    pub duration: Duration,
}

/// The Fly Machines API call `call` is, by its method and path, if it is one
/// the registry makes to boot a family: `create_app`, `create_volume` or
/// `create_machine`.
#[must_use]
pub fn fly_call_name(call: &Call) -> Option<&'static str> {
    if call.method != "POST" {
        return None;
    }
    let path = call.path.split('?').next().unwrap_or_default();
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    match segments.as_slice() {
        ["v1", "apps"] => Some("create_app"),
        ["v1", "apps", app, "volumes"] if !app.is_empty() => Some("create_volume"),
        ["v1", "apps", app, "machines"] if !app.is_empty() => Some("create_machine"),
        _ => None,
    }
}

/// A timing named `<prefix>.<call name>` for each call [`fly_call_name`]
/// knows, in order. Other calls are left out.
#[must_use]
pub fn fly_call_timings(prefix: &str, calls: &[Call]) -> Vec<Timing> {
    calls
        .iter()
        .filter_map(|call| {
            let name = fly_call_name(call)?;
            Some(Timing::new(format!("{prefix}.{name}"), call.duration))
        })
        .collect()
}

/// A running recorder on a free port on 127.0.0.1. Dropping it stops
/// accepting connections; open ones end when either side closes.
pub struct Recorder {
    addr: SocketAddr,
    calls: Arc<Mutex<Vec<Call>>>,
    stopping: Arc<AtomicBool>,
    acceptor: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Starts relaying to `upstream`.
    ///
    /// # Errors
    ///
    /// A message, if no local port can be bound.
    pub fn start(upstream: SocketAddr) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|err| format!("recorder: binding a local port: {err}"))?;
        let addr = listener
            .local_addr()
            .map_err(|err| format!("recorder: reading its address: {err}"))?;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let stopping = Arc::new(AtomicBool::new(false));
        let acceptor = {
            let calls = Arc::clone(&calls);
            let stopping = Arc::clone(&stopping);
            thread::spawn(move || accept(&listener, upstream, &calls, &stopping))
        };
        Ok(Self {
            addr,
            calls,
            stopping,
            acceptor: Some(acceptor),
        })
    }

    /// The base URL to give the client, such as `http://127.0.0.1:41235`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The calls completed so far, in the order they completed.
    #[must_use]
    pub fn calls(&self) -> Vec<Call> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        // Wakes the acceptor, which then sees the flag.
        let _ = TcpStream::connect(self.addr);
        if let Some(acceptor) = self.acceptor.take() {
            let _ = acceptor.join();
        }
    }
}

fn accept(
    listener: &TcpListener,
    upstream: SocketAddr,
    calls: &Arc<Mutex<Vec<Call>>>,
    stopping: &AtomicBool,
) {
    for client in listener.incoming() {
        if stopping.load(Ordering::SeqCst) {
            return;
        }
        let Ok(client) = client else { continue };
        let calls = Arc::clone(calls);
        thread::spawn(move || {
            if let Err(err) = relay(&client, upstream, &calls) {
                eprintln!("e2e: recorder: {err}");
            }
            let _ = client.shutdown(Shutdown::Both);
        });
    }
}

/// Relays calls on one client connection until either side closes it.
fn relay(client: &TcpStream, upstream: SocketAddr, calls: &Mutex<Vec<Call>>) -> io::Result<()> {
    let mut from_client = BufReader::new(client.try_clone()?);
    let mut to_client = client.try_clone()?;
    let server = TcpStream::connect(upstream)?;
    let mut from_server = BufReader::new(server.try_clone()?);
    let mut to_server = server;

    while let Some(head) = read_head(&mut from_client)? {
        let started = Instant::now();
        let request = Head::parse(&head);
        to_server.write_all(&head)?;
        copy_body(&mut from_client, &mut to_server, request.request_body())?;

        let (status, until_close) = loop {
            let Some(head) = read_head(&mut from_server)? else {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("no response to {} {}", request.method, request.target),
                ));
            };
            let response = Head::parse(&head);
            to_client.write_all(&head)?;
            let status = response.status();
            if (100..200).contains(&status) {
                continue;
            }
            let body = response.response_body(&request.method, status);
            copy_body(&mut from_server, &mut to_client, body)?;
            break (status, body == Body::UntilClose);
        };

        calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Call {
                method: request.method,
                path: request.target,
                status,
                duration: started.elapsed(),
            });
        if until_close {
            break;
        }
    }
    Ok(())
}

/// Reads a message head, up to and including its blank line. `None` if the
/// stream ends before the first byte.
fn read_head(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut head = Vec::new();
    loop {
        let start = head.len();
        if reader.read_until(b'\n', &mut head)? == 0 {
            if head.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the stream ended inside a message head",
            ));
        }
        let line = &head[start..];
        if line == b"\r\n" || line == b"\n" {
            return Ok(Some(head));
        }
    }
}

/// How a message's body is framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Body {
    Empty,
    Length(u64),
    Chunked,
    UntilClose,
}

/// The parts of a head the relay needs.
struct Head {
    /// The request method, or the response's HTTP version.
    method: String,
    /// The request target, or the response's status code.
    target: String,
    chunked: bool,
    length: Option<u64>,
}

impl Head {
    fn parse(raw: &[u8]) -> Self {
        let text = String::from_utf8_lossy(raw);
        let mut lines = text.lines();
        let mut first = lines.next().unwrap_or_default().split(' ');
        let method = first.next().unwrap_or_default().to_owned();
        let target = first.next().unwrap_or_default().to_owned();
        let mut chunked = false;
        let mut length = None;
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            if name.eq_ignore_ascii_case("transfer-encoding") {
                chunked |= value.to_ascii_lowercase().contains("chunked");
            } else if name.eq_ignore_ascii_case("content-length") {
                length = value.parse().ok();
            }
        }
        Self {
            method,
            target,
            chunked,
            length,
        }
    }

    fn status(&self) -> u16 {
        self.target.parse().unwrap_or(0)
    }

    fn request_body(&self) -> Body {
        match (self.chunked, self.length) {
            (true, _) => Body::Chunked,
            (false, Some(n)) => Body::Length(n),
            (false, None) => Body::Empty,
        }
    }

    fn response_body(&self, request_method: &str, status: u16) -> Body {
        if request_method == "HEAD" || status == 204 || status == 304 {
            return Body::Empty;
        }
        match (self.chunked, self.length) {
            (true, _) => Body::Chunked,
            (false, Some(n)) => Body::Length(n),
            (false, None) => Body::UntilClose,
        }
    }
}

/// Copies one body from `from` to `to`, byte for byte.
fn copy_body(from: &mut impl BufRead, to: &mut impl Write, body: Body) -> io::Result<()> {
    match body {
        Body::Empty => Ok(()),
        Body::Length(n) => copy_exactly(from, to, n),
        Body::UntilClose => io::copy(from, to).map(drop),
        Body::Chunked => loop {
            let mut size_line = Vec::new();
            from.read_until(b'\n', &mut size_line)?;
            to.write_all(&size_line)?;
            let size = chunk_size(&size_line)?;
            if size == 0 {
                // The trailers, if any, and the blank line that ends them.
                let trailers = read_head(from)?.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::UnexpectedEof, "no end to a chunked body")
                })?;
                return to.write_all(&trailers);
            }
            // The chunk's data, then its CRLF.
            copy_exactly(from, to, size + 2)?;
        },
    }
}

fn copy_exactly(from: &mut impl Read, to: &mut impl Write, n: u64) -> io::Result<()> {
    let copied = io::copy(&mut from.take(n), to)?;
    if copied == n {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("the stream ended after {copied} of {n} body bytes"),
        ))
    }
}

fn chunk_size(line: &[u8]) -> io::Result<u64> {
    let text = String::from_utf8_lossy(line);
    let hex = text.split(';').next().unwrap_or_default().trim();
    u64::from_str_radix(hex, 16).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a bad chunk size line: {text:?}"),
        )
    })
}
