//! Moved from HuakunShen/space-lens `packages/space-lens` — working tree state of
//! 544e82aa6a093d6ff2746e3d96bf5f858819df96 (2026-09-11) plus that tree's uncommitted
//! eviction-progress work (EvictionProgressState, pause/cancel, bounded-concurrency
//! tuning and its tests). Diff against the source tree to audit; the code is otherwise
//! byte-identical. Consumers alias this package back as `space-lens` to keep their
//! `space_lens::` imports unchanged.
#![deny(clippy::all)]

pub mod clean;
pub mod cloud;
pub mod git;
pub mod local_scan;
pub mod locality;
pub mod scanner;
pub mod snapshot;
mod wire_path;

pub use snapshot::{
  CapabilityState, NodeFlag, NodeKind, NodeScanState, PlatformCapabilities, SnapshotEnvelope,
  SnapshotNode,
};

pub use clean::{
  build_removal_plan, delete_path, execute_removal_plan, find_candidates, find_local_candidates,
  CandidateOptions, CandidateReport, CleanupCandidate, CleanupPreset, RemovalEntry, RemovalOutcome,
  RemovalPlan,
};
pub use git::{find_dirty_git_repos, DirtyGitRepo, DirtyGitRepoOptions};
pub use local_scan::{
  scan_local_directory, scan_local_directory_with_progress, LocalScanCancellation, LocalScanNode,
  LocalScanProgress, LocalScanReport, ScanCoverage, ScanIssue, ScanVolume,
};
pub use scanner::{
  measure_path, scan_directory, scan_directory_cooperative, scan_directory_cooperative_bounded,
  scan_directory_observed, BoundedScanOutcome, IgnoredMode, ScanBudget, ScanControl, ScanError,
  ScanNode, ScanObserver, ScanOptions, ScanOutcome, ScanProgress,
};
