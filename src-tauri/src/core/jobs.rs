//! Lightweight background-job coordination: progress events + cancellation.
//!
//! Long-running Tauri commands run on `spawn_blocking` and report progress via
//! `job://progress` events. Cancellation is cooperative: the UI calls
//! `job_cancel(id)` and the worker checks `is_cancelled(id)` between items.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct JobProgress {
    pub id: String,
    pub kind: String,
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub message: Option<String>,
    pub finished: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
pub struct Jobs {
    pub(crate) library_access: Arc<std::sync::atomic::AtomicIsize>,
    app: Arc<Mutex<Option<AppHandle>>>,
    cancelled: Arc<Mutex<HashSet<String>>>,
}

impl Jobs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attach(&self, app: AppHandle) {
        if let Ok(mut guard) = self.app.lock() {
            *guard = Some(app);
        }
    }

    /// Clear a stale cancel flag before a new job with the same id starts.
    pub fn start(&self, id: &str) {
        if let Ok(mut set) = self.cancelled.lock() {
            set.remove(id);
        }
    }

    pub fn cancel(&self, id: &str) {
        if let Ok(mut set) = self.cancelled.lock() {
            set.insert(id.to_string());
        }
    }

    pub fn is_cancelled(&self, id: &str) -> bool {
        self.cancelled
            .lock()
            .map(|set| set.contains(id))
            .unwrap_or(false)
    }

    pub fn finish(&self, id: &str) {
        if let Ok(mut set) = self.cancelled.lock() {
            set.remove(id);
        }
    }

    pub fn is_attached(&self) -> bool {
        self.app.lock().map(|a| a.is_some()).unwrap_or(false)
    }

    pub fn emit(&self, progress: &JobProgress) {
        if let Ok(guard) = self.app.lock() {
            if let Some(app) = guard.as_ref() {
                let _ = app.emit("job://progress", progress);
            }
        }
    }
}

/// Helper to emit a progress tick for one job.
pub struct JobReporter<'a> {
    jobs: &'a Jobs,
    id: String,
    kind: &'a str,
}

impl<'a> JobReporter<'a> {
    pub fn new(jobs: &'a Jobs, id: &str, kind: &'a str) -> Self {
        jobs.start(id);
        Self {
            jobs,
            id: id.to_string(),
            kind,
        }
    }

    /// Start a job instance with a unique id (`<kind>:<uuid8>`) so two
    /// overlapping runs of the same kind never share a cancel flag; `kind`
    /// stays the stable label the UI keys on.
    pub fn spawn(jobs: &'a Jobs, kind: &'a str) -> Self {
        let id = format!("{kind}:{}", &uuid::Uuid::new_v4().to_string()[..8]);
        jobs.start(&id);
        Self { jobs, id, kind }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn progress(&self, phase: &str, done: u64, total: u64, message: Option<&str>) {
        self.jobs.emit(&JobProgress {
            id: self.id.clone(),
            kind: self.kind.to_string(),
            phase: phase.to_string(),
            done,
            total,
            message: message.map(str::to_string),
            finished: false,
            cancelled: false,
            error: None,
        });
    }

    pub fn cancelled(&self) -> bool {
        self.jobs.is_cancelled(&self.id)
    }

    pub fn finish_ok(&self, message: Option<&str>) {
        self.jobs.emit(&JobProgress {
            id: self.id.clone(),
            kind: self.kind.to_string(),
            phase: "done".to_string(),
            done: 1,
            total: 1,
            message: message.map(str::to_string),
            finished: true,
            cancelled: false,
            error: None,
        });
        self.jobs.finish(&self.id);
    }

    pub fn finish_err(&self, error: &str) {
        self.jobs.emit(&JobProgress {
            id: self.id.clone(),
            kind: self.kind.to_string(),
            phase: "error".to_string(),
            done: 0,
            total: 0,
            message: None,
            finished: true,
            cancelled: false,
            error: Some(error.to_string()),
        });
        self.jobs.finish(&self.id);
    }

    pub fn finish_cancelled(&self) {
        self.jobs.emit(&JobProgress {
            id: self.id.clone(),
            kind: self.kind.to_string(),
            phase: "cancelled".to_string(),
            done: 0,
            total: 0,
            message: None,
            finished: true,
            cancelled: true,
            error: None,
        });
        self.jobs.finish(&self.id);
    }
}
