//! clove: copy-on-write git worktrees.
//!
//! A repository gets one *golden* disk image: a worktree of the base branch with
//! dependencies installed and dev environments warmed. A *clone* is a
//! `clonefile(2)` copy of that image file (O(1), no extra disk until written),
//! mounted and registered as a regular git worktree. Only the setup steps whose
//! inputs changed since the golden commit run in the clone. On Linux the golden
//! image and clones are btrfs subvolumes in one image per repo (see `backend`).

pub mod agent_update;
pub mod agents;
pub mod attention;
pub mod backend;
pub mod brand;
pub mod candidates;
pub mod checkpoint;
pub(crate) mod clone_state;
pub mod close;
pub mod config;
pub mod detect;
pub mod diff;
pub mod doctor;
pub(crate) mod error;
pub(crate) mod events;
pub mod git;
pub mod groups;
pub mod history;
pub mod identity;
pub mod index_stat;
mod layout;
#[cfg(test)]
mod lifecycle_tests;
pub mod lineage;
pub mod machines;
pub mod memo;
pub(crate) mod names;
pub mod open_with;
pub mod opencode;
pub(crate) mod ops;
pub mod patch;
pub mod preview;
pub(crate) mod procs;
pub mod prune;
pub(crate) mod refs;
pub(crate) mod rename;
pub mod repo;
pub mod repo_order;
pub mod service;
pub mod sessions;
pub mod settings;
pub mod shellrc;
pub mod spare;
pub mod stats;
pub(crate) mod steps;
pub mod suggest;
pub(crate) mod toolchains;
pub mod trash;
pub mod update;
pub mod upgrade;
pub mod usage;
pub mod util;
pub(crate) mod venv;
pub mod watch;
pub(crate) mod worktrees;

pub use attention::{AgentSession, Attention, Reason};
pub use candidates::RepoCandidate;
pub use checkpoint::{CheckpointInfo, CheckpointMeta, ForkOptions, RewindOptions, Rewound};
pub use clone_state::StatusPart;
pub use close::{CloseOptions, ClosePlan, Closed, PrStep, RemoteStep};
pub use config::{Config, Exec, Step};
pub use diff::CloneDiff;
pub use error::Refusal;
pub use events::{Event, Reporter, Silent, Timing};
pub use identity::Identity;
pub use lineage::{Forest, TreeRow};
pub use ops::{
    BranchCandidate, CancelledRefresh, DeinitAll, DeinitClone, DeinitPlan, Freshness, GoldenStatus,
    LOCK_WAIT, NewOptions, REFRESH_WAIT, RefreshOptions, RefreshOutcome, RefreshProgress, RefreshRun,
    RefreshStep, RefreshStepState, Removal, RemoveOptions, RepoStatus, RepoSummary, Teardown, WAIT_STEP,
    is_lock_wait, signalled, trap_cancel_signals,
};
pub use preview::{InitPreview, PreviewStep};
pub use procs::{CloneProcess, Refused, Stopped};
pub use prune::{Checks, Cleanup, MergeCheck, Pr, PrState, PrWatch, PruneCache, Verdict, WorktreeCheck};
pub use refs::{GitRef, RefKind};
pub use rename::{BranchChoice, RenameOptions, RenamePlan, Renamed};
pub use repo::{CloneInfo, CloneMeta, Clove, GoldenMeta, RepoRecord, known_repos, state_home};
pub use trash::{PurgeWhy, Purged, Restored, TrashEntry, TrashItem, TrashSummary};
pub use usage::{AllUsage, Inside, InsideEntry, RepoUsage, Split, UsageItem, UsageKind};
pub use worktrees::{AdoptOptions, OtherWorktree};
