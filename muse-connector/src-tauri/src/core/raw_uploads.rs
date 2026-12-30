//! Bounded, process-local upload reservations. Only blocking workers touch files.
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::sync::watch;

use super::{api::ApiOptions, handle, path_guard::Resolved, token};

pub const DEFAULT_RAW_WRITE_CHUNK_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_RAW_WRITE_CHUNK_BYTES: u64 = 32 * 1024 * 1024;
pub const DEFAULT_RAW_WRITE_MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_RAW_WRITE_FILE_BYTES_CAP: u64 = 4 * 1024 * 1024 * 1024;
pub const DEFAULT_RAW_WRITE_MAX_STAGING_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_CONCURRENT_RAW_UPLOADS: usize = 4;
pub const RAW_UPLOAD_IDLE_TTL_SECS: u64 = 30 * 60;

#[derive(Default)]
pub(crate) struct RawUploads {
    table: Mutex<Table>,
}

#[derive(Default)]
struct Table {
    paused: bool,
    sessions: HashMap<String, Arc<Session>>,
}

#[derive(PartialEq)]
pub(crate) struct Owner {
    pub token_id: String,
    pub rotation_epoch: u64,
}

pub(crate) struct Upload {
    pub owner: Owner,
    pub root: String,
    pub rel: String,
    pub resolved: Resolved,
    pub total: u64,
    pub expected: Option<String>,
    pub if_version: Option<String>,
}

pub(crate) struct Session {
    pub id: String,
    pub upload: Upload,
    in_flight: AtomicBool,
    cancelled: watch::Sender<bool>,
    progress: Mutex<Progress>,
}

struct Progress {
    staged: Option<handle::StagedWrite>,
    hash: Sha256,
    received: u64,
    last_activity: Instant,
}

pub(crate) enum Error {
    Missing,
    Busy,
    Paused,
    Full,
    Quota,
    File(handle::Error),
}

pub(crate) struct Status {
    pub received: u64,
    pub expires_at: String,
}

impl RawUploads {
    pub fn begin(&self, upload: Upload, opts: &ApiOptions) -> Result<Arc<Session>, Error> {
        let session = Arc::new(Session {
            id: format!("upl_{}", token::generate()),
            upload,
            in_flight: AtomicBool::new(false),
            cancelled: watch::channel(false).0,
            progress: Mutex::new(Progress {
                staged: None,
                hash: Sha256::new(),
                received: 0,
                last_activity: Instant::now(),
            }),
        });
        // Reserve before creating a file. A concurrent stop can see the reservation
        // and will wait for this worker, even during begin_staged_write.
        let mut progress = session.progress.lock().unwrap();
        {
            let mut table = self.table.lock().unwrap();
            if table.paused {
                return Err(Error::Paused);
            }
            if table.sessions.len()
                >= opts
                    .max_concurrent_raw_uploads
                    .min(MAX_CONCURRENT_RAW_UPLOADS)
            {
                return Err(Error::Full);
            }
            let reserved: u64 = table.sessions.values().map(|s| s.upload.total).sum();
            if session.upload.total > opts.max_raw_write_staging.saturating_sub(reserved) {
                return Err(Error::Quota);
            }
            if table.sessions.contains_key(&session.id) {
                return Err(Error::Busy);
            }
            table.sessions.insert(session.id.clone(), session.clone());
        }
        match handle::begin_staged_write(&session.upload.resolved) {
            Ok(staged) => progress.staged = Some(staged),
            Err(error) => {
                self.remove(&session);
                return Err(Error::File(error));
            }
        }
        progress.last_activity = Instant::now();
        drop(progress);
        Ok(session)
    }

    pub fn get(&self, id: &str, owner: &Owner) -> Result<Arc<Session>, Error> {
        let table = self.table.lock().unwrap();
        if table.paused {
            return Err(Error::Missing);
        }
        table
            .sessions
            .get(id)
            .filter(|s| s.upload.owner == *owner && !*s.cancelled.borrow())
            .cloned()
            .ok_or(Error::Missing)
    }

    fn remove(&self, session: &Session) {
        // Keep the reservation until the file has actually been closed.
        self.table.lock().unwrap().sessions.remove(&session.id);
    }

    pub fn abort(&self, session: &Session) -> bool {
        session.cancelled.send_replace(true);
        let mut progress = session.progress.lock().unwrap_or_else(|e| e.into_inner());
        let staged = progress.staged.take();
        let active = staged.is_some();
        if let Some(file) = staged {
            file.abort();
        }
        self.remove(session);
        active
    }

    fn snapshot(&self) -> Vec<Arc<Session>> {
        self.table
            .lock()
            .unwrap()
            .sessions
            .values()
            .cloned()
            .collect()
    }

    pub fn abort_token(&self, id: &str) {
        self.retain(|session| session.upload.owner.token_id != id);
    }

    pub fn retain(&self, mut keep: impl FnMut(&Session) -> bool) {
        for session in self.snapshot() {
            if !keep(&session) {
                self.abort(&session);
            }
        }
    }

    pub fn abort_all(&self) {
        for session in self.snapshot() {
            self.abort(&session);
        }
    }

    pub fn pause(&self) {
        self.table.lock().unwrap().paused = true;
        self.abort_all();
    }

    pub fn resume(&self) {
        self.table.lock().unwrap().paused = false;
    }

    pub fn gc(&self, ttl: Duration) {
        for session in self.snapshot() {
            // Never queue behind another session's disk work on a request path.
            if let Ok(mut progress) = session.progress.try_lock()
                && !session.in_flight.load(Ordering::Acquire)
                && progress.last_activity.elapsed() > ttl
            {
                session.cancelled.send_replace(true);
                if let Some(staged) = progress.staged.take() {
                    staged.abort();
                }
                self.remove(&session);
            }
        }
    }

    pub fn finish(&self, flight: &Flight) -> Result<(), Error> {
        let session = &flight.0;
        let mut progress = session.progress.lock().unwrap();
        if *session.cancelled.borrow() || self.table.lock().unwrap().paused {
            return Err(Error::Missing);
        }
        let staged = progress.staged.take().ok_or(Error::Missing)?;
        let result = staged.commit();
        self.remove(session);
        result.map_err(Error::File)
    }
}

impl Session {
    pub fn status(&self, ttl: Duration) -> Result<Status, Error> {
        let progress = self.progress.lock().unwrap();
        if progress.staged.is_none() || *self.cancelled.borrow() {
            return Err(Error::Missing);
        }
        let remaining = ttl.saturating_sub(progress.last_activity.elapsed());
        let expires_at = chrono::Utc::now()
            .checked_add_signed(
                chrono::TimeDelta::from_std(remaining).unwrap_or(chrono::TimeDelta::MAX),
            )
            .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC);
        Ok(Status {
            received: progress.received,
            expires_at: expires_at.to_rfc3339(),
        })
    }

    pub fn acquire(self: &Arc<Self>) -> Result<Flight, Error> {
        self.in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Busy)?;
        Ok(Flight(self.clone()))
    }

    pub async fn cancelled(&self) {
        let _ = self.cancelled.subscribe().wait_for(|v| *v).await;
    }
}

// Moved into each blocking frame job. Cancelling the HTTP future cannot
// release exclusivity while an already-dispatched write is still running.
pub(crate) struct Flight(pub Arc<Session>);

impl Flight {
    pub fn append(&self, bytes: &[u8]) -> Result<(), Error> {
        let mut progress = self.0.progress.lock().unwrap();
        if *self.0.cancelled.borrow() {
            return Err(Error::Missing);
        }
        let staged = progress.staged.as_mut().ok_or(Error::Missing)?;
        if let Err(error) = staged.write_chunk(bytes) {
            // write_all may have made partial progress. Never resume that file.
            progress.staged.take();
            return Err(Error::File(error));
        }
        progress.hash.update(bytes);
        progress.received += bytes.len() as u64;
        progress.last_activity = Instant::now();
        Ok(())
    }

    pub fn digest(&self) -> String {
        let progress = self.0.progress.lock().unwrap();
        format!("{:x}", progress.hash.clone().finalize())
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.0.in_flight.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase4c_06_10_guard_drop_and_epoch_fence() {
        let dir = std::env::temp_dir().join(format!("muse-staged-{}", token::generate()));
        std::fs::create_dir(&dir).unwrap();
        let roots = [("root".to_owned(), dir.clone())].into();
        let uploads = RawUploads::default();
        let opts = ApiOptions {
            max_concurrent_raw_uploads: 1,
            max_raw_write_staging: 1,
            ..Default::default()
        };
        let owner = |rotation_epoch| Owner {
            token_id: "test".into(),
            rotation_epoch,
        };
        let begin = || {
            let mut resolved = crate::core::path_guard::resolve(&roots, "root", "out").unwrap();
            resolved.reject_reparse = true;
            uploads.begin(
                Upload {
                    owner: owner(1),
                    root: "root".into(),
                    rel: "out".into(),
                    resolved,
                    total: 1,
                    expected: None,
                    if_version: None,
                },
                &opts,
            )
        };
        let session = begin().ok().unwrap();
        assert!(matches!(
            uploads.get(&session.id, &owner(2)),
            Err(Error::Missing)
        ));
        let flight = session.acquire().ok().unwrap();
        uploads.gc(Duration::ZERO);
        assert!(matches!(begin(), Err(Error::Full)));
        assert!(matches!(session.acquire(), Err(Error::Busy)));
        drop(flight);
        let retry = session.acquire().ok().unwrap();
        assert!(retry.append(b"a").is_ok());
        uploads.abort_token("test");
        assert!(matches!(retry.append(b"b"), Err(Error::Missing)));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert!(begin().is_ok());
        uploads.abort_all();
        std::fs::remove_dir(dir).unwrap();
    }
}
