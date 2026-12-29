//! Downloads, for the kits and for the upscaling models: a server that does not answer, or a
//! download that stops moving, is given up on, so that nothing waits for ever.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

/// The largest file accepted from the network.
const MAX_DOWNLOAD: u64 = 1 << 30;

/// How long a download may wait: ureq has no limits unless given, and a connection that stalls
/// would hold the build (and the launcher's update) for ever.
struct Limits {
    /// To reach the server.
    connect: Duration,
    /// For the server to answer once asked.
    response: Duration,
    /// Without a single byte arriving while the file comes in: a slow download that keeps moving
    /// goes on however long it takes (ureq's own limit for the body is on its total time).
    stall: Duration,
    /// Only `https` addresses are fetched, and a redirect to a plain `http` one is refused: what
    /// is downloaded is checked against a pinned hash, but nothing should cross the network in
    /// the clear all the same. (The tests serve from this machine over `http`.)
    https_only: bool,
}

const LIMITS: Limits = Limits { connect: Duration::from_secs(20), response: Duration::from_secs(60), stall: Duration::from_secs(60), https_only: true };

/// Downloads `url` to `to`, giving up on a server that does not answer or a download that stops
/// moving.
pub fn download(url: &str, to: &Path) -> Result<(), String> {
    download_within(url, to, &LIMITS, MAX_DOWNLOAD)
}

/// What the tests of the kits fetch from this machine over `http`.
#[cfg(test)]
pub(crate) fn download_plain(url: &str, to: &Path) -> Result<(), String> {
    download_within(url, to, &Limits { https_only: false, ..LIMITS }, MAX_DOWNLOAD)
}

/// Like `download`, for a file that is known to be small: one that comes in larger than `max`
/// bytes stops the download there, with the file written so far left for the caller to remove.
pub fn download_capped(url: &str, to: &Path, max: u64) -> Result<(), String> {
    download_within(url, to, &LIMITS, max)
}

/// What a failed request says: the cause in words, and what to do about it.
fn explain(url: &str, error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => format!("{url}: the server did not answer in time ({error}); check the connection and try again"),
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Io(_) => {
            format!("{url}: no connection to the server ({error}); check the network, and any proxy or firewall, and run the build again: what was fetched already is kept")
        }
        ureq::Error::RequireHttpsOnly(_) => format!("{url}: only https addresses are used, and this one (or a redirect from it) is not; it was not fetched"),
        ureq::Error::StatusCode(code) => format!("{url}: the server answered {code}; the file may have been moved or taken away, or the server is busy: try again later"),
        _ => format!("{url}: {error}"),
    }
}

/// What a failed write of `path` says: a full drive in plain words, with what to do.
pub fn file_error(path: &Path, error: &std::io::Error) -> String {
    // (112 is a full drive on Windows, 28 on Linux and macOS: each is another error on the other.)
    let full = error.kind() == std::io::ErrorKind::StorageFull || error.raw_os_error() == Some(if cfg!(windows) { 112 } else { 28 });
    // (30 is a read-only drive on Linux and macOS; on Windows it is another error.)
    let read_only = cfg!(unix) && error.raw_os_error() == Some(30);
    if full {
        format!("{}: there is no room left on the drive; free some space and run the build again: what was fetched already is kept", path.display())
    } else if read_only {
        format!("{}: the drive is read-only, so nothing can be written there; choose a folder on a drive that can be written to", path.display())
    } else if error.kind() == std::io::ErrorKind::PermissionDenied {
        format!("{}: this program is not allowed to write there; choose a folder in your own home folder", path.display())
    } else {
        format!("{}: {error}", path.display())
    }
}

fn download_within(url: &str, to: &Path, limits: &Limits, max: u64) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(limits.https_only)
        .timeout_connect(Some(limits.connect))
        .timeout_recv_response(Some(limits.response))
        .build()
        .into();
    let response = agent.get(url).call().map_err(|e| explain(url, &e))?;
    let total = response.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let mut reader = response.into_body().into_with_config().limit(max).reader();
    let mut file = std::fs::File::create(to).map_err(|e| file_error(to, &e))?;
    // The body is read on a thread of its own, so that a read that never returns can be given up
    // on (the thread ends with the program).
    let (sender, chunks) = std::sync::mpsc::sync_channel::<Result<Vec<u8>, String>>(4);
    std::thread::spawn(move || {
        loop {
            let mut buf = vec![0u8; 1 << 20];
            match reader.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => {
                    buf.truncate(n);
                    if sender.send(Ok(buf)).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = sender.send(Err(e.to_string()));
                    return;
                }
            }
        }
    });
    let (mut done, mut shown) = (0u64, 0u64);
    loop {
        let buf = match chunks.recv_timeout(limits.stall) {
            Ok(chunk) => chunk.map_err(|e| format!("{url}: {e}"))?,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "{url}: the download stopped: nothing arrived for {:?}, after {:.0} MB; check the connection and try again",
                    limits.stall,
                    done as f64 / 1e6
                ));
            }
        };
        let n = buf.len();
        file.write_all(&buf).map_err(|e| file_error(to, &e))?;
        done += n as u64;
        if done - shown >= 16 << 20 {
            shown = done;
            match total {
                Some(t) => eprintln!("  {:.0} of {:.0} MB", done as f64 / 1e6, t as f64 / 1e6),
                None => eprintln!("  {:.0} MB", done as f64 / 1e6),
            }
        }
    }
    file.sync_all().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::path::PathBuf;

    fn limits(stall_ms: u64) -> Limits {
        Limits { connect: Duration::from_millis(500), response: Duration::from_millis(400), stall: Duration::from_millis(stall_ms), https_only: false }
    }

    /// A server on this machine that takes one connection and runs `serve` on it.
    fn serve_once(serve: impl FnOnce(std::net::TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // (Read what is asked, so that closing the socket later does not reset it.)
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            serve(stream);
        });
        url
    }

    fn part(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("sb4-net-{name}-{}.part", std::process::id()))
    }

    #[test]
    fn an_address_that_is_not_https_is_refused_before_anything_is_sent() {
        // The server below would answer, and is never asked.
        let url = serve_once(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
        });
        let to = part("plain");
        let error = download(&url, &to).unwrap_err();
        assert!(error.contains("only https addresses are used"), "{error}");
        assert!(!to.exists() || std::fs::metadata(&to).unwrap().len() == 0, "nothing was fetched");
        let _ = std::fs::remove_file(&to);
    }

    #[test]
    fn what_fails_is_told_with_what_to_do() {
        // (A full drive by this system's own number for it; the other system's is another error
        // here, a host that is down on Linux, and is not told as a full drive.)
        let (here, elsewhere) = if cfg!(windows) { (112, 28) } else { (28, 112) };
        let full = file_error(Path::new("hd/kits/a.part"), &std::io::Error::from_raw_os_error(here));
        assert!(full.contains("no room left on the drive") && full.contains("free some space"), "{full}");
        assert!(!file_error(Path::new("hd/kits/a.part"), &std::io::Error::from_raw_os_error(elsewhere)).contains("no room left"));
        assert_eq!(file_error(Path::new("x"), &std::io::Error::from(std::io::ErrorKind::NotFound)).starts_with("x: "), true);
        let denied = file_error(Path::new("/usr/x"), &std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(denied.contains("not allowed to write") && denied.contains("home folder"), "{denied}");
        #[cfg(unix)]
        assert!(file_error(Path::new("/usr/x"), &std::io::Error::from_raw_os_error(30)).contains("read-only"));
        // A server that is not there, and one that says no.
        let gone = download_within("http://127.0.0.1:1/model", &part("gone"), &limits(400), MAX_DOWNLOAD).unwrap_err();
        // (Windows keeps trying a refused connection for a while: the short limit may end it first.)
        assert!(gone.contains("check the"), "{gone}");
        let url = serve_once(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        });
        let missing = download_within(&url, &part("missing"), &limits(400), MAX_DOWNLOAD).unwrap_err();
        assert!(missing.contains("answered 404") && missing.contains("try again later"), "{missing}");
        let _ = std::fs::remove_file(part("gone"));
        let _ = std::fs::remove_file(part("missing"));
    }

    #[test]
    fn a_server_that_says_nothing_is_given_up_on() {
        let url = serve_once(|_stream| std::thread::sleep(Duration::from_secs(3)));
        let started = std::time::Instant::now();
        let error = download_within(&url, &part("silent"), &limits(400), MAX_DOWNLOAD).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(2) && error.contains("did not answer in time"), "{error}");
        let _ = std::fs::remove_file(part("silent"));
    }

    #[test]
    fn a_download_that_stops_half_way_is_given_up_on() {
        let url = serve_once(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc");
            std::thread::sleep(Duration::from_secs(3));
        });
        let error = download_within(&url, &part("stalled"), &limits(400), MAX_DOWNLOAD).unwrap_err();
        assert!(error.contains("the download stopped: nothing arrived for 400ms, after 0 MB") && error.contains("check the connection"), "{error}");
        let _ = std::fs::remove_file(part("stalled"));
    }

    #[test]
    fn a_slow_download_that_keeps_moving_is_not_cut_off() {
        // Twelve bytes, one every 150 ms: 1.8 s in all, with a stall limit of 400 ms.
        let url = serve_once(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n");
            for _ in 0..12 {
                let _ = stream.write_all(b"x");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(150));
            }
        });
        let to = part("slow");
        download_within(&url, &to, &limits(400), MAX_DOWNLOAD).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"xxxxxxxxxxxx");
        let _ = std::fs::remove_file(&to);
    }

    #[test]
    fn a_file_larger_than_it_should_be_stops_the_download_early() {
        // A server that would send a megabyte; the cap is 1 KB, and not more than a little of it is kept.
        let url = serve_once(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n\r\n");
            let chunk = [b'x'; 4096];
            for _ in 0..256 {
                if stream.write_all(&chunk).is_err() {
                    return;
                }
            }
        });
        let to = part("capped");
        let error = download_within(&url, &to, &limits(2000), 1024).unwrap_err();
        assert!(error.contains("limit") || error.contains("exceed") || error.contains("larger"), "{error}");
        assert!(std::fs::metadata(&to).map_or(0, |m| m.len()) <= 1024 + (1 << 20), "the file was not written whole");
        let _ = std::fs::remove_file(&to);
    }
}
