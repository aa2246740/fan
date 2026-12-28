//! Unix-socket client used by the CLI and the menu-bar UI.

use crate::protocol::{
    decode_status, read_json_line, socket_candidates, write_json_line, Request, JSON_LINE_BUF_BYTES,
};
use crate::status::StatusSnapshot;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::time::Duration;

const NO_LISTENER: &str = "no fanbar daemon or UI is listening (start fan.app or `fanbar daemon`)";

/// Send `req` on one already-connected stream and decode the status line.
fn request_stream(
    mut stream: UnixStream,
    path: &str,
    req: &Request,
) -> Result<StatusSnapshot, String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    let line = req.encode_line()?;
    write_json_line(&mut stream, &line).map_err(|e| format!("write {path}: {e}"))?;
    let mut reader = BufReader::with_capacity(JSON_LINE_BUF_BYTES, stream);
    let response = read_json_line(&mut reader).map_err(|e| format!("read {path}: {e}"))?;
    if response.trim().is_empty() {
        return Err("empty response from fanbar socket".into());
    }
    decode_status(&response)
}

/// Connect to the first listening candidate and exchange `req` on that same stream.
pub fn request(explicit: Option<&str>, req: &Request) -> Result<StatusSnapshot, String> {
    for path in socket_candidates(explicit) {
        if let Ok(stream) = UnixStream::connect(&path) {
            return request_stream(stream, &path, req);
        }
    }
    Err(NO_LISTENER.into())
}

pub fn request_at(path: &str, req: &Request) -> Result<StatusSnapshot, String> {
    let stream = UnixStream::connect(path).map_err(|e| format!("connect {path}: {e}"))?;
    request_stream(stream, path, req)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{encode_status, read_json_line};
    use crate::status::StatusSnapshot;
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn request_connects_only_once() {
        let path = format!("/tmp/fanbar-once-{}.sock", std::process::id());
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        // Use a blocking connection for the request. Darwin may propagate
        // O_NONBLOCK from a listener before the client has written any data.
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let line = read_json_line(&mut BufReader::new(&stream)).unwrap();
            assert_eq!(Request::decode_line(&line).unwrap(), Request::status());
            let payload = encode_status(&StatusSnapshot::error("probe")).unwrap();
            stream.write_all(payload.as_bytes()).unwrap();
            listener
        });

        let status = request(Some(&path), &Request::status()).unwrap();
        assert_eq!(status, StatusSnapshot::error("probe"));
        // The synchronous client has finished. Any extra connection is now
        // queued, so there is no scheduling delay or spin loop to guess at.
        let listener = server.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        std::fs::remove_file(&path).unwrap();
    }
}
