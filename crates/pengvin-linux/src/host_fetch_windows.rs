//! A GET on Windows: Windows' own `curl.exe` from the title's process, on the thread that waits for
//! the answer. Cancelling ends curl, which ends the wait.

use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};

use super::{Answer, CHUNK, CURL, Curl, Get, TRUNCATED, errno_of, seconds};

#[derive(Default)]
struct Running {
    cancelled: bool,
    curl: Option<Child>,
}

pub struct End {
    get: Get,
    running: Mutex<Running>,
}

impl End {
    pub(crate) fn new(get: Get) -> End {
        End { get, running: Mutex::default() }
    }

    fn running(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Stops the GET behind `end`: [`answer`] then fails.
pub fn cancel(end: &End) {
    let mut running = end.running();
    running.cancelled = true;
    if let Some(curl) = &mut running.curl {
        let _ = curl.kill();
    }
}

/// Makes the GET behind `end`.
pub fn answer(end: &End) -> io::Result<Answer> {
    with(&CURL, end)
}

/// The last head in `out` and where the body starts, once all heads are there: curl writes each head it
/// is sent (one for each redirect, and those of interim answers) before the one body it keeps.
fn heads(out: &[u8]) -> Option<(u32, usize)> {
    let mut at = 0;
    loop {
        let end = at + out[at..].windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let head = String::from_utf8_lossy(&out[at..end]);
        let status: u32 = head.split_whitespace().nth(1)?.parse().ok()?;
        let moved = (300..400).contains(&status)
            && head.lines().any(|line| line.get(..9).is_some_and(|name| name.eq_ignore_ascii_case("location:")));
        if !moved && status >= 200 {
            return Some((status, end));
        }
        at = end;
    }
}

fn with(curl: &Curl, end: &End) -> io::Result<Answer> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let get = &end.get;
    let gone = || io::Error::from(io::ErrorKind::ConnectionAborted);
    let mut out = {
        let mut running = end.running();
        if running.cancelled {
            return Err(gone());
        }
        let mut child = match Command::new(curl.program)
            .args(["-q", "--silent", "--globoff", "--location", "--max-redirs", "10"])
            .args(["--proto", curl.protocols, "--proto-redir", curl.protocols])
            .args(["--connect-timeout", &seconds(get.connect_timeout_ms), "--max-time", &seconds(get.timeout_ms)])
            // The heads come before the body on the one output: Windows has no `/dev/stderr` to name.
            .args(["--user-agent", "", "--dump-header", "-", "--suppress-connect-headers", "--header", "@-", "--url", &get.url])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()
        {
            Ok(child) => child,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Answer::failed(libc::ENOSYS)),
            Err(_) => return Ok(Answer::failed(libc::EIO)),
        };
        if let Some(mut stdin) = child.stdin.take() {
            for line in &get.headers {
                let _ = writeln!(stdin, "{line}");
            }
        }
        let out = child.stdout.take().ok_or_else(gone)?;
        running.curl = Some(child);
        out
    };
    let mut read = Vec::new();
    let mut buf = vec![0u8; CHUNK];
    let mut truncated = false;
    let mut head = None;
    // curl keeps the time limits itself, and its end is the end of its output.
    loop {
        match out.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => read.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        head = head.or_else(|| heads(&read));
        if head.is_some_and(|(_, body)| (read.len() - body) as u64 > get.body_cap) {
            truncated = true;
            break;
        }
    }
    let mut running = end.running();
    let mut child = running.curl.take().ok_or_else(gone)?;
    let cancelled = running.cancelled;
    drop(running);
    if truncated {
        let _ = child.kill();
    }
    let code = child.wait().ok().and_then(|status| status.code());
    if cancelled {
        return Err(gone());
    }
    let mut body = |from: usize| {
        let mut body = read.split_off(from);
        body.truncate(get.body_cap as usize);
        body
    };
    Ok(match (truncated, code, head) {
        (true, _, Some((status, from))) => Answer { error: 0, status, flags: TRUNCATED, body: body(from) },
        (false, Some(0), Some((status, from))) => Answer { error: 0, status, flags: 0, body: body(from) },
        (false, Some(0), None) => Answer::failed(libc::EPROTO),
        (false, Some(code), _) => Answer::failed(errno_of(code)),
        _ => Answer::failed(libc::ETIMEDOUT),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Duration;

    const PLAIN: Curl = Curl { program: "curl", protocols: "=http" };

    /// The GET's end, and what a server on this machine was sent.
    fn served(answers: Vec<Vec<u8>>, headers: &str, cap: u64) -> (io::Result<Answer>, Vec<String>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let serving = std::thread::spawn(move || {
            answers
                .into_iter()
                .map(|answer| {
                    let (mut peer, _) = server.accept().unwrap();
                    let mut asked = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = peer.read(&mut buf).unwrap();
                        asked.extend_from_slice(&buf[..n]);
                    }
                    let _ = peer.write_all(&answer);
                    String::from_utf8_lossy(&asked).into_owned()
                })
                .collect()
        });
        let get = Get::any_scheme(&format!("http://127.0.0.1:{port}/a?b=[1]"), headers, 5000, 0, cap).unwrap();
        (with(&PLAIN, &End::new(get)), serving.join().unwrap())
    }

    #[test]
    fn a_get_follows_a_redirect_and_keeps_the_last_body() {
        let moved = b"HTTP/1.1 302 Found\r\nLocation: /b\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone".to_vec();
        let last = b"HTTP/1.1 404 Not Found\r\nContent-Length: 11\r\nConnection: close\r\n\r\nHTTP/ hello".to_vec();
        let (answer, asked) = served(vec![moved, last], "X-One: 1\r\n", 100);
        assert_eq!(answer.unwrap(), Answer { error: 0, status: 404, flags: 0, body: b"HTTP/ hello".to_vec() });
        assert!(asked[0].starts_with("GET /a?b=[1] ") && asked[0].contains("X-One: 1") && asked[1].starts_with("GET /b "));
        assert!(!asked[0].to_lowercase().contains("user-agent"));
    }

    #[test]
    fn a_long_body_is_cut_and_a_refused_one_told() {
        let mut long = b"HTTP/1.1 200 OK\r\nContent-Length: 300000\r\nConnection: close\r\n\r\n".to_vec();
        long.resize(long.len() + 300_000, 7);
        let (answer, _) = served(vec![long], "", 1000);
        let answer = answer.unwrap();
        assert_eq!((answer.status, answer.flags, answer.body.len()), (200, TRUNCATED, 1000));
        let get = Get::any_scheme("http://127.0.0.1:1/", "", 5000, 0, 10).unwrap();
        assert_eq!(with(&PLAIN, &End::new(get)).unwrap().error, libc::ECONNREFUSED);
    }

    #[test]
    fn cancelling_ends_the_wait() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let get = Get::any_scheme(&format!("http://{}/", server.local_addr().unwrap()), "", 60_000, 0, 10).unwrap();
        let end = std::sync::Arc::new(End::new(get));
        let other = end.clone();
        let waiting = std::thread::spawn(move || with(&PLAIN, &other));
        std::thread::sleep(Duration::from_millis(300));
        let started = std::time::Instant::now();
        cancel(&end);
        assert!(waiting.join().unwrap().is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
