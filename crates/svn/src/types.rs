use std::fmt;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Authentication,
    Certificate,
    UpgradeRequired,
    OutOfDate,
    Locked,
    Permission,
    StorageFull,
    Network,
    Cancelled,
    Invalid,
    Stale,
    Unsupported,
    Conflict,
    TooLarge,
    Io,
    Svn,
    Git,
    UnknownOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkingCopy {
    /// Git worktrees use a commit ID and a branch, never an SVN revision.
    pub git: Option<Box<crate::git::GitInfo>>,
    pub root: PathBuf,
    pub uuid: String,
    pub url: String,
    pub repository_root: String,
    pub relative_url: String,
    /// Revision of the root directory only, as of open().
    pub revision: u64,
    pub format: u32,
    pub store_pristine: bool,
}

/// Local BASE revisions across a working copy, independent of repository HEAD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevisionRange {
    pub low: u64,
    pub high: u64,
    pub switched: bool,
    pub sparse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Normal,
    Modified,
    Added,
    Deleted,
    Unversioned,
    Incomplete,
    Missing,
    Conflicted,
    Replaced,
    Obstructed,
    Ignored,
    External,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub stage: Option<crate::git::Stage>,
    pub path: PathBuf,
    pub is_dir: bool,
    pub status: Status,
    pub revision: Option<u64>,
    pub props_modified: bool,
    pub props_conflicted: bool,
    pub tree_conflicted: bool,
    pub moved_from: Option<PathBuf>,
    pub moved_to: Option<PathBuf>,
    pub copied: bool,
    /// A repository file lock, retained on commit.
    pub locked: bool,
    /// Administrative working-copy lock, which must block writes.
    pub wc_locked: bool,
    pub switched: bool,
    pub boundary: bool,
}
impl Entry {
    pub fn conflicted(&self) -> bool {
        self.status == Status::Conflicted || self.tree_conflicted || self.props_conflicted
    }
    pub fn committable(&self) -> bool {
        !self.conflicted()
            && self.stage != Some(crate::git::Stage::Partial)
            && !self.wc_locked
            && !self.boundary
            && !self.switched
            && (!self.copied || self.moved_from.is_some())
            && (matches!(
                self.status,
                Status::Modified | Status::Added | Status::Deleted
            ) || (self.status == Status::Normal && self.props_modified))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    pub conflicts: Vec<Conflict>,
    pub wc_locked: bool,
    /// A checkout or update was interrupted. Only update may resume it.
    pub incomplete: bool,
}
impl Snapshot {
    pub fn require_complete(&self) -> Result<()> {
        self.require_unlocked()?;
        if self.incomplete {
            return Err(Error::new(
                ErrorKind::Stale,
                "Incomplete working copy. Review the interrupted operation and update before writing.",
            ));
        }
        Ok(())
    }
    pub fn require_unlocked(&self) -> Result<()> {
        if self.wc_locked {
            return Err(Error::new(
                ErrorKind::Locked,
                "SVN working copy is locked. Check other clients and any interrupted operations, then refresh.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    /// A zero-byte file appeared or disappeared without any text hunks.
    pub empty_file: Option<Status>,
    pub unified: String,
    pub properties: String,
    pub binary: bool,
    pub truncated: bool,
    pub old_size: Option<u64>,
    pub new_size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub revision: u64,
    pub author: String,
    pub date: String,
    pub message: String,
    pub paths: Vec<LogPath>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPath {
    pub path: String,
    pub action: String,
    pub copy_from: Option<String>,
    pub copy_revision: Option<u64>,
    pub is_dir: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Commit,
    Revert,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub action: Action,
    pub explicit: Vec<PathBuf>,
    pub targets: Vec<PathBuf>,
    pub impacts: Vec<Impact>,
    pub remaining: usize,
    pub(crate) guard: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Impact {
    pub entry: Entry,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Selected,
    AddedParent,
    MovePair,
    Subtree,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitResult {
    pub revision: u64,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conflict {
    pub path: PathBuf,
    pub text: bool,
    pub binary: bool,
    pub properties: bool,
    pub tree: bool,
    pub details: String,
    pub base: Option<PathBuf>,
    pub local: Option<PathBuf>,
    pub incoming: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merge {
    /// Resolve a single fully reviewed conflict without modifying the working result.
    pub can_accept_working: bool,
    pub conflict: Conflict,
    pub base: String,
    pub local: String,
    pub incoming: String,
    pub working: String,
    pub(crate) guard: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    Text(String),
    Local,
    Incoming,
    Working,
}
