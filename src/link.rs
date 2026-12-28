//! The menu-bar UI's data source, re-evaluated on every refresh.
//!
//! The helper can be installed, upgraded, or restarted while the UI is already
//! running, so the UI must never settle on one source at launch.

use crate::client;
use crate::daemon::{self, Shared};
use crate::engine;
use crate::protocol::Request;
use crate::status::{helper_installed, StatusSnapshot};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

pub struct Link {
    candidates: Vec<String>,
    /// Index of the helper that answered our latest status request.
    writer: Cell<Option<usize>>,
    /// In-process engine, used only until a helper answers.
    local: RefCell<Option<Arc<Shared>>>,
}

impl Link {
    /// `candidates` are tried in order. If none answers, a local engine is
    /// started and served on `user_socket`.
    pub fn open(mut candidates: Vec<String>, user_socket: String) -> Result<Self, String> {
        let mut local = None;
        if first_answer(&candidates, &Request::status_summary()).is_none() {
            let shared = Shared::new(false, "ui");
            daemon::install_failsafe(shared.clone());
            daemon::spawn_user_server(user_socket.clone(), shared.clone())?;
            // Never mistake our own server for a helper.
            candidates.retain(|path| *path != user_socket);
            local = Some(shared);
        }
        Ok(Self {
            candidates,
            local: RefCell::new(local),
            writer: Cell::default(),
        })
    }

    pub fn request(&self, req: &Request) -> StatusSnapshot {
        // Never retry a write on a different socket or in the local engine.
        // The first peer could already have applied it before disconnecting.
        if req.op != "status" {
            let Some(index) = self.writer.get() else {
                return StatusSnapshot::error("no verified helper");
            };
            return client::request_at(&self.candidates[index], req).unwrap_or_else(|e| {
                self.writer.set(None);
                StatusSnapshot::error(e)
            });
        }
        self.writer.set(None);
        if let Some((index, status)) = first_answer(&self.candidates, req) {
            self.shutdown();
            if status.ok && status.helper && status.smc_writable {
                self.writer.set(Some(index));
            }
            return status;
        }
        let status = match &*self.local.borrow() {
            Some(local) => local.handle(req),
            None => engine::local_snapshot(),
        };
        status.without_helper(helper_installed())
    }

    /// Stop the local engine, if any. A helper keeps running in its own mode.
    pub fn shutdown(&self) {
        if let Some(local) = self.local.take() {
            local.shutdown();
        }
    }
}

fn first_answer(candidates: &[String], req: &Request) -> Option<(usize, StatusSnapshot)> {
    candidates
        .iter()
        .enumerate()
        .find_map(|(i, path)| client::request_at(path, req).ok().map(|s| (i, s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{encode_status, read_json_line};
    use std::io::{BufReader, Write};
    use std::os::unix::net::UnixListener;

    #[test]
    fn losing_the_verified_helper_cannot_redirect_a_write_to_another_peer() {
        let base = format!("/tmp/fb-link-{}", std::process::id());
        let helper = UnixListener::bind(&base).unwrap();
        let alternate = format!("{base}-fallback");
        let fallback = UnixListener::bind(&alternate).unwrap();
        fallback.set_nonblocking(true).unwrap();
        let path = base.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut client, _) = helper.accept().unwrap();
                let line = read_json_line(&mut BufReader::new(&client)).unwrap();
                assert_eq!(Request::decode_line(&line).unwrap().op, "status");
                let mut status = StatusSnapshot::error("fixture");
                status.ok = true;
                status.helper = true;
                status.smc_writable = true;
                client
                    .write_all(encode_status(&status).unwrap().as_bytes())
                    .unwrap();
            }
            std::fs::remove_file(path).unwrap();
        });
        let link = Link::open(vec![base, alternate.clone()], "unused".into()).unwrap();
        assert!(link.request(&Request::status_summary()).helper);
        server.join().unwrap();
        assert!(!link.request(&Request::exhaust_curve("35:2000,45:4000")).ok);
        assert_eq!(
            fallback.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        std::fs::remove_file(alternate).unwrap();
    }
}
