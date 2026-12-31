//! Synchronous SVN and Git adapters. Call from a worker and serialize writes per root.
mod conflict;
pub mod git;
mod plan;
mod preview;
mod process;
mod read;
mod revisions;
mod types;
mod xml;
pub use process::canonical as canonical_path;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
pub use types::*;
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct Svn {
    executable: PathBuf,
    config_dir: PathBuf,
    credentials: Option<(String, Zeroizing<String>)>,
    cancel: Arc<AtomicBool>,
}

impl Svn {
    pub fn new(executable: PathBuf, config_dir: PathBuf) -> Self {
        Self {
            executable,
            config_dir,
            credentials: None,
            cancel: Arc::default(),
        }
    }

    pub fn with_credentials(mut self, username: String, password: String) -> Self {
        self.credentials = Some((username, Zeroizing::new(password)));
        self
    }
    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn version(&self) -> Result<String> {
        self.probe()
    }
    pub fn open(&self, path: &Path) -> Result<WorkingCopy> {
        self.identify(path)
    }
    pub fn checkout(&self, url: &str, dest: &Path, revision: Option<u64>) -> Result<WorkingCopy> {
        self.check_out(url, dest, revision)
    }
    pub fn status(&self, wc: &WorkingCopy) -> Result<Snapshot> {
        self.snapshot(wc)
    }
    pub fn tree(&self, wc: &WorkingCopy, dir: &Path) -> Result<Vec<Entry>> {
        self.children(wc, dir)
    }
    pub fn diff(&self, wc: &WorkingCopy, path: &Path) -> Result<Diff> {
        self.local_diff(wc, path, false)
    }
    /// Ask SVN for up to 20,000 lines of context. The 2 MiB / 20,000 line preview limit still applies.
    pub fn diff_expanded(&self, wc: &WorkingCopy, path: &Path) -> Result<Diff> {
        self.local_diff(wc, path, true)
    }
    /// Pass Path::new(".") for the entire working copy. Start at HEAD with None.
    pub fn log(
        &self,
        wc: &WorkingCopy,
        path: &Path,
        start: Option<u64>,
        limit: usize,
    ) -> Result<Vec<LogEntry>> {
        self.history(wc, path, start, limit)
    }
    pub fn history_diff(&self, wc: &WorkingCopy, revision: u64, path: &LogPath) -> Result<Diff> {
        self.revision_diff(wc, revision, path)
    }

    pub fn add(&self, wc: &WorkingCopy, paths: &[PathBuf]) -> Result<()> {
        self.add_paths(wc, paths)
    }
    pub fn move_path(&self, wc: &WorkingCopy, from: &Path, to: &Path) -> Result<()> {
        self.move_local(wc, from, to)
    }
    pub fn plan(&self, wc: &WorkingCopy, action: Action, paths: &[PathBuf]) -> Result<Plan> {
        self.make_plan(wc, action, paths)
    }
    pub fn commit(&self, wc: &WorkingCopy, plan: &Plan, message: &str) -> Result<CommitResult> {
        self.commit_plan(wc, plan, message)
    }
    pub fn revert(&self, wc: &WorkingCopy, plan: &Plan) -> Result<()> {
        self.revert_plan(wc, plan)
    }
    pub fn delete(&self, wc: &WorkingCopy, plan: &Plan) -> Result<()> {
        self.delete_plan(wc, plan)
    }
    pub fn update(&self, wc: &WorkingCopy) -> Result<Snapshot> {
        self.update_root(wc)
    }
    pub fn merge(&self, wc: &WorkingCopy, path: &Path) -> Result<Merge> {
        self.merge_inputs(wc, path)
    }
    pub fn resolve(&self, wc: &WorkingCopy, merge: &Merge, resolution: Resolution) -> Result<()> {
        self.accept_merge(wc, merge, resolution)
    }
}

pub fn has_conflict_markers(text: &str) -> bool {
    conflict::markers(text.as_bytes())
}
pub fn validate_url(url: &str) -> Result<()> {
    repository_url(url).map(|_| ())
}
/// Validate and parse an address exactly as checkout does, before any network IO.
pub fn repository_url(url: &str) -> Result<url::Url> {
    process::url_check(url)
}
