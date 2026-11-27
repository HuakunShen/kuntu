use ignore::gitignore::{Gitignore, GitignoreBuilder};
use rayon::iter::ParallelBridge;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IgnoredMode {
  Exclude,
  Summarize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanOptions {
  pub directories: Vec<PathBuf>,
  pub ignore_hidden: bool,
  pub full_path: bool,
  pub respect_gitignore: bool,
  pub ignored_mode: IgnoredMode,
  /// Descend into symlinked directories. Off by default: symlinked project
  /// checkouts are measured as link nodes instead of being traversed, which
  /// keeps scans from wandering into external trees (and symlink cycles).
  #[serde(default)]
  pub follow_symlinks: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanNode {
  pub name: String,
  #[serde(serialize_with = "crate::wire_path::serialize")]
  pub path: PathBuf,
  pub size: u64,
  pub children: Vec<ScanNode>,
  pub depth: u32,
  pub ignored: bool,
  pub collapsed: bool,
}

#[derive(Clone, Default)]
pub struct ScanControl {
  cancelled: Arc<AtomicBool>,
  visited: Arc<AtomicU64>,
  admitted: Arc<AtomicU64>,
  completed: Arc<AtomicU64>,
  bytes: Arc<AtomicU64>,
  budget_exhausted: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Debug)]
pub struct ScanBudget {
  pub max_admitted_nodes: u64,
  pub max_estimated_bytes: u64,
}

impl ScanControl {
  pub fn cancel(&self) {
    self.cancelled.store(true, Ordering::Release);
  }

  pub fn is_cancelled(&self) -> bool {
    self.cancelled.load(Ordering::Acquire)
  }

  pub fn progress(&self) -> ScanProgress {
    self.progress_with_hook(&NoopProgressSnapshotHook)
  }

  fn progress_with_hook(&self, hook: &dyn ProgressSnapshotHook) -> ScanProgress {
    loop {
      // Load in reverse causal order. A completed release includes the
      // preceding visit and admission, and a visited release includes its
      // preceding admission. The retry is a final guard against publishing a
      // tuple that violates that causal chain.
      let completed = self.completed.load(Ordering::Acquire);
      hook.after_completed_load();
      let visited = self.visited.load(Ordering::Acquire);
      let admitted = self.admitted.load(Ordering::Acquire);
      let bytes = self.bytes.load(Ordering::Acquire);
      if completed <= visited && visited <= admitted {
        return ScanProgress {
          visited,
          admitted,
          completed,
          bytes,
        };
      }
      std::hint::spin_loop();
    }
  }

  #[allow(
    deprecated,
    reason = "retain build compatibility before AtomicU64::try_update"
  )]
  fn increment(counter: &AtomicU64) {
    let _ = counter.fetch_update(Ordering::Release, Ordering::Relaxed, |value| {
      Some(value.saturating_add(1))
    });
  }

  #[allow(
    deprecated,
    reason = "retain build compatibility before AtomicU64::try_update"
  )]
  fn add_bytes(&self, bytes: u64) {
    let _ = self
      .bytes
      .fetch_update(Ordering::Release, Ordering::Relaxed, |value| {
        Some(value.saturating_add(bytes))
      });
  }
}

trait ProgressSnapshotHook {
  fn after_completed_load(&self) {}
}

struct NoopProgressSnapshotHook;

impl ProgressSnapshotHook for NoopProgressSnapshotHook {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanProgress {
  pub visited: u64,
  pub admitted: u64,
  pub completed: u64,
  pub bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScanError {
  pub message: String,
}

impl std::fmt::Display for ScanError {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    formatter.write_str(&self.message)
  }
}

impl std::error::Error for ScanError {}

#[derive(Debug)]
pub enum ScanOutcome {
  Completed {
    roots: Vec<ScanNode>,
    progress: ScanProgress,
  },
  Cancelled {
    progress: ScanProgress,
  },
  Deadline {
    progress: ScanProgress,
  },
  Failed(ScanError),
}

/// Result of the additive bounded API. Kept separate so adding bounded-scan
/// outcomes does not break exhaustive matches on the established
/// `ScanOutcome` used by standalone callers.
#[derive(Debug)]
pub enum BoundedScanOutcome {
  Completed {
    roots: Vec<ScanNode>,
    progress: ScanProgress,
  },
  Cancelled {
    progress: ScanProgress,
  },
  Deadline {
    progress: ScanProgress,
  },
  BudgetExceeded {
    progress: ScanProgress,
  },
  Failed(ScanError),
}

enum ScanTraversalOutcome {
  Completed {
    roots: Vec<ScanNode>,
    progress: ScanProgress,
  },
  Cancelled {
    roots: Vec<ScanNode>,
    progress: ScanProgress,
  },
  Deadline {
    progress: ScanProgress,
  },
  BudgetExceeded {
    progress: ScanProgress,
  },
  Failed(ScanError),
}

impl From<ScanTraversalOutcome> for ScanOutcome {
  fn from(outcome: ScanTraversalOutcome) -> Self {
    match outcome {
      ScanTraversalOutcome::Completed { roots, progress } => Self::Completed { roots, progress },
      ScanTraversalOutcome::Cancelled { progress, .. } => Self::Cancelled { progress },
      ScanTraversalOutcome::Deadline { progress } => Self::Deadline { progress },
      // The legacy entry point supplies no node/byte budget, so this is only
      // a defensive mapping if a future traversal source adds one internally.
      ScanTraversalOutcome::BudgetExceeded { .. } => Self::Failed(ScanError {
        message: "unbounded scan unexpectedly exceeded a budget".into(),
      }),
      ScanTraversalOutcome::Failed(error) => Self::Failed(error),
    }
  }
}

impl From<ScanTraversalOutcome> for BoundedScanOutcome {
  fn from(outcome: ScanTraversalOutcome) -> Self {
    match outcome {
      ScanTraversalOutcome::Completed { roots, progress } => Self::Completed { roots, progress },
      ScanTraversalOutcome::Cancelled { progress, .. } => Self::Cancelled { progress },
      ScanTraversalOutcome::Deadline { progress } => Self::Deadline { progress },
      ScanTraversalOutcome::BudgetExceeded { progress } => Self::BudgetExceeded { progress },
      ScanTraversalOutcome::Failed(error) => Self::Failed(error),
    }
  }
}

type IgnoreStack = Vec<Arc<Gitignore>>;
pub(crate) type SeenInodes = Arc<Mutex<HashSet<(u64, u64)>>>;

pub(crate) fn new_seen_inodes() -> SeenInodes {
  Arc::new(Mutex::new(HashSet::new()))
}

enum WalkOutcome<T> {
  Completed(T),
  Skipped,
  Cancelled,
  Failed(ScanError),
}

trait TraversalHook: Send + Sync {
  fn on_staged_entry(&self) {}
  fn after_enumeration(&self, _path: &Path) {}
  fn before_admission(&self, _path: &Path) {}
  fn before_collapsed_entry(&self, _path: &Path) {}
  fn before_metadata(&self, _path: &Path) {}
  fn after_metadata(&self, _path: &Path) {}
  fn before_inode_mutation(&self, _path: &Path) {}
  fn after_inode_mutation(&self, _path: &Path) {}
  fn deadline_reached(&self, deadline: Instant) -> bool {
    Instant::now() >= deadline
  }
}

struct NoopTraversalHook;

impl TraversalHook for NoopTraversalHook {}

struct WalkContext<'a> {
  control: &'a ScanControl,
  observer: Option<&'a ScanObserver>,
  options: &'a ScanOptions,
  seen_inodes: SeenInodes,
  seen_dirs: SeenInodes,
  budget: Option<ScanBudget>,
  estimated_bytes: AtomicU64,
  staged_bytes: AtomicU64,
  deadline: Option<Instant>,
  hook: Arc<dyn TraversalHook>,
}

struct StageGuard<'a> {
  staged_bytes: &'a AtomicU64,
  bytes: u64,
}

impl Drop for StageGuard<'_> {
  fn drop(&mut self) {
    self.staged_bytes.fetch_sub(self.bytes, Ordering::AcqRel);
  }
}

#[derive(Clone, Copy)]
struct NodeState {
  depth: u32,
  ignored: bool,
  collapsed: bool,
}

impl WalkContext<'_> {
  fn cancelled(&self) -> bool {
    self.control.is_cancelled()
      || self
        .observer
        .is_some_and(|observer| observer.cancelled.load(Ordering::Acquire))
  }

  fn should_stop(&self) -> bool {
    self.cancelled()
      || self.control.budget_exhausted.load(Ordering::Acquire)
      || self
        .deadline
        .is_some_and(|deadline| self.hook.deadline_reached(deadline))
  }

  fn stopped_outcome(&self, roots: Vec<ScanNode>) -> ScanTraversalOutcome {
    let progress = self.control.progress();
    if self.control.budget_exhausted.load(Ordering::Acquire) {
      ScanTraversalOutcome::BudgetExceeded { progress }
    } else if self.cancelled() {
      ScanTraversalOutcome::Cancelled { roots, progress }
    } else {
      ScanTraversalOutcome::Deadline { progress }
    }
  }

  #[allow(
    deprecated,
    reason = "retain build compatibility before AtomicU64::try_update"
  )]
  fn admit(&self, path: &Path) -> bool {
    let estimate = (path.as_os_str().len() as u64).saturating_add(256);
    if let Some(budget) = self.budget {
      if self
        .estimated_bytes
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
          value
            .checked_add(estimate)
            .filter(|next| *next <= budget.max_estimated_bytes)
        })
        .is_err()
      {
        self.control.budget_exhausted.store(true, Ordering::Release);
        return false;
      }
      if self
        .control
        .admitted
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
          value
            .checked_add(1)
            .filter(|next| *next <= budget.max_admitted_nodes)
        })
        .is_err()
      {
        self.control.budget_exhausted.store(true, Ordering::Release);
        return false;
      }
    } else {
      ScanControl::increment(&self.control.admitted);
    }
    true
  }

  fn remaining_entries(&self) -> Option<usize> {
    self.budget.map(|budget| {
      budget
        .max_admitted_nodes
        .saturating_sub(self.control.admitted.load(Ordering::Acquire))
        .min(usize::MAX as u64) as usize
    })
  }

  #[allow(
    deprecated,
    reason = "retain build compatibility before AtomicU64::try_update"
  )]
  fn stage_entries(
    &self,
    mut entries: std::fs::ReadDir,
  ) -> Option<(Vec<std::io::Result<std::fs::DirEntry>>, StageGuard<'_>)> {
    let mut staged = Vec::new();
    let mut guard = StageGuard {
      staged_bytes: &self.staged_bytes,
      bytes: 0,
    };
    let remaining = self.remaining_entries();
    loop {
      if self.should_stop() {
        return None;
      }
      let Some(entry) = entries.next() else { break };
      self.hook.on_staged_entry();
      if self.should_stop() {
        return None;
      }
      if remaining.is_some_and(|n| staged.len() >= n) {
        self.control.budget_exhausted.store(true, Ordering::Release);
        return None;
      }
      let estimate = entry.as_ref().map_or(256, |item| {
        (item.path().as_os_str().len() as u64).saturating_add(256)
      });
      if let Some(budget) = self.budget {
        if self
          .staged_bytes
          .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value
              .checked_add(estimate)
              .filter(|next| *next <= budget.max_estimated_bytes)
          })
          .is_err()
        {
          self.control.budget_exhausted.store(true, Ordering::Release);
          return None;
        }
        guard.bytes = guard.bytes.saturating_add(estimate);
      }
      staged.push(entry);
    }
    Some((staged, guard))
  }

  fn visit(&self) {
    ScanControl::increment(&self.control.visited);
  }

  fn complete(&self) {
    ScanControl::increment(&self.control.completed);
  }

  fn count_bytes(&self, is_dir: bool, bytes: u64) {
    self.control.add_bytes(bytes);
    if let Some(observer) = self.observer {
      observer
        .files
        .fetch_add(u64::from(!is_dir), Ordering::Relaxed);
      observer.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
  }
}

/// Live view of a running scan. Set `cancelled` to stop the walk.
#[derive(Debug, Default)]
pub struct ScanObserver {
  pub cancelled: AtomicBool,
  pub files: AtomicU64,
  pub bytes: AtomicU64,
}

/// Scan with live file and allocated-byte counters. If cancelled, only roots
/// completed before the interruption may be returned. Discard that partial tree.
pub fn scan_directory_observed(options: ScanOptions, observer: &ScanObserver) -> Vec<ScanNode> {
  match scan_directory_cooperative_inner(
    options,
    ScanControl::default(),
    None,
    None,
    Some(observer),
    Arc::new(NoopTraversalHook),
  ) {
    ScanTraversalOutcome::Completed { roots, .. }
    | ScanTraversalOutcome::Cancelled { roots, .. } => roots,
    _ => Vec::new(),
  }
}

pub fn scan_directory(options: ScanOptions) -> Vec<ScanNode> {
  match scan_directory_cooperative(options, ScanControl::default(), None) {
    ScanOutcome::Completed { roots, .. } => roots,
    ScanOutcome::Cancelled { .. } | ScanOutcome::Deadline { .. } | ScanOutcome::Failed(_) => {
      Vec::new()
    }
  }
}

pub fn scan_directory_cooperative(
  options: ScanOptions,
  control: ScanControl,
  deadline: Option<Instant>,
) -> ScanOutcome {
  scan_directory_cooperative_inner(
    options,
    control,
    deadline,
    None,
    None,
    Arc::new(NoopTraversalHook),
  )
  .into()
}

/// Rejects an incomplete traversal before exposing a tree. Admission and estimated
/// retained-node bytes are charged atomically before recursive work starts.
pub fn scan_directory_cooperative_bounded(
  options: ScanOptions,
  control: ScanControl,
  deadline: Option<Instant>,
  budget: ScanBudget,
) -> BoundedScanOutcome {
  scan_directory_cooperative_inner(
    options,
    control,
    deadline,
    Some(budget),
    None,
    Arc::new(NoopTraversalHook),
  )
  .into()
}

#[cfg(test)]
fn scan_directory_cooperative_with_hook(
  options: ScanOptions,
  control: ScanControl,
  deadline: Option<Instant>,
  hook: Arc<dyn TraversalHook>,
) -> ScanOutcome {
  scan_directory_cooperative_inner(options, control, deadline, None, None, hook).into()
}

fn scan_directory_cooperative_inner(
  options: ScanOptions,
  control: ScanControl,
  deadline: Option<Instant>,
  budget: Option<ScanBudget>,
  observer: Option<&ScanObserver>,
  hook: Arc<dyn TraversalHook>,
) -> ScanTraversalOutcome {
  let context = WalkContext {
    control: &control,
    observer,
    options: &options,
    seen_inodes: new_seen_inodes(),
    seen_dirs: new_seen_inodes(),
    budget,
    estimated_bytes: AtomicU64::new(0),
    staged_bytes: AtomicU64::new(0),
    deadline,
    hook,
  };
  let mut roots = Vec::new();

  for directory in &options.directories {
    if context.should_stop() {
      return context.stopped_outcome(roots);
    }
    if !context.admit(directory) {
      return context.stopped_outcome(roots);
    }
    match scan_path(
      directory,
      &[],
      NodeState {
        depth: 0,
        ignored: false,
        collapsed: false,
      },
      &context,
    ) {
      WalkOutcome::Completed(root) => roots.push(root),
      WalkOutcome::Skipped => {}
      WalkOutcome::Cancelled => return context.stopped_outcome(roots),
      WalkOutcome::Failed(error) => {
        if context.should_stop() {
          return context.stopped_outcome(roots);
        }
        return ScanTraversalOutcome::Failed(error);
      }
    }
  }

  if context.should_stop() {
    return context.stopped_outcome(roots);
  }
  ScanTraversalOutcome::Completed {
    roots,
    progress: control.progress(),
  }
}

pub fn measure_path(path: &Path) -> u64 {
  measure_path_inner(path, false)
}

/// Like [`measure_path`], but resolves symlinked directories to their target
/// contents when `follow_symlinks` is set.
pub fn measure_path_inner(path: &Path, follow_symlinks: bool) -> u64 {
  let seen_inodes = new_seen_inodes();
  let seen_dirs = new_seen_inodes();
  summarize_path(path, &seen_inodes, &seen_dirs, follow_symlinks)
}

/// Resolve a symlinked path to its target metadata when following is enabled.
pub(crate) fn effective_metadata(
  path: &Path,
  metadata: std::fs::Metadata,
  follow_symlinks: bool,
) -> Option<std::fs::Metadata> {
  if follow_symlinks && metadata.is_symlink() {
    std::fs::metadata(path).ok()
  } else {
    Some(metadata)
  }
}

/// Mark a directory as visited when following symlinks. Returns false when the
/// directory was already visited, which cuts symlink cycles and double counts.
pub(crate) fn mark_dir_visited(
  path: &Path,
  metadata: &std::fs::Metadata,
  seen_dirs: &SeenInodes,
) -> bool {
  match inode_key(path, metadata) {
    Some(key) => match seen_dirs.lock() {
      Ok(mut seen) => seen.insert(key),
      Err(_) => true,
    },
    None => true,
  }
}

fn scan_path(
  path: &Path,
  ignore_stack: &[Arc<Gitignore>],
  state: NodeState,
  context: &WalkContext<'_>,
) -> WalkOutcome<ScanNode> {
  let options = context.options;
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  context.visit();

  context.hook.before_metadata(path);
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  let metadata_result = std::fs::symlink_metadata(path)
    .ok()
    .and_then(|metadata| effective_metadata(path, metadata, options.follow_symlinks));
  context.hook.after_metadata(path);
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  let metadata = match metadata_result {
    Some(metadata) => metadata,
    None => {
      context.complete();
      return WalkOutcome::Skipped;
    }
  };
  let own_size = match unique_allocated_size_cooperative(path, &metadata, context) {
    WalkOutcome::Completed(size) => size,
    WalkOutcome::Skipped => {
      context.complete();
      return WalkOutcome::Skipped;
    }
    WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
    WalkOutcome::Failed(error) => return WalkOutcome::Failed(error),
  };
  let is_dir = metadata.is_dir();
  if is_dir && options.follow_symlinks && !mark_dir_visited(path, &metadata, &context.seen_dirs) {
    context.complete();
    return WalkOutcome::Skipped;
  }
  context.count_bytes(is_dir, own_size);

  if !is_dir {
    context.complete();
    return WalkOutcome::Completed(ScanNode {
      name: display_name(path, options.full_path),
      path: path.to_path_buf(),
      size: own_size,
      children: vec![],
      depth: state.depth,
      ignored: state.ignored,
      collapsed: state.collapsed,
    });
  }

  let current_stack = if options.respect_gitignore && !state.collapsed {
    append_gitignore(path, ignore_stack)
  } else {
    ignore_stack.to_vec()
  };

  if state.collapsed {
    let children_size = match summarize_dir_children_cooperative(path, context) {
      WalkOutcome::Completed(size) => size,
      WalkOutcome::Skipped => 0,
      WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
      WalkOutcome::Failed(error) => return WalkOutcome::Failed(error),
    };
    context.complete();
    return WalkOutcome::Completed(ScanNode {
      name: display_name(path, options.full_path),
      path: path.to_path_buf(),
      size: own_size.saturating_add(children_size),
      children: vec![],
      depth: state.depth,
      ignored: state.ignored,
      collapsed: state.collapsed,
    });
  }

  let entries = std::fs::read_dir(path);
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  let children = match entries {
    Ok(entries) => {
      let Some((entries, _staging)) = context.stage_entries(entries) else {
        return WalkOutcome::Cancelled;
      };
      context.hook.after_enumeration(path);
      if context.should_stop() {
        return WalkOutcome::Cancelled;
      }
      let outcomes = entries
        .into_par_iter()
        .map(|entry| {
          if context.should_stop() {
            return WalkOutcome::Cancelled;
          }
          let entry = match entry {
            Ok(entry) => entry,
            Err(_) => return WalkOutcome::Skipped,
          };
          let entry_path = entry.path();
          let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => return WalkOutcome::Skipped,
          };
          if options.ignore_hidden && is_hidden(&entry_path) {
            return WalkOutcome::Skipped;
          }
          let is_entry_dir = file_type.is_dir()
            || (options.follow_symlinks
              && file_type.is_symlink()
              && std::fs::metadata(&entry_path).is_ok_and(|metadata| metadata.is_dir()));

          let is_ignored =
            options.respect_gitignore && is_gitignored(&entry_path, is_entry_dir, &current_stack);
          if is_ignored && options.ignored_mode == IgnoredMode::Exclude {
            return WalkOutcome::Skipped;
          }

          let collapse_child =
            is_ignored && options.ignored_mode == IgnoredMode::Summarize && is_entry_dir;

          context.hook.before_admission(&entry_path);
          if context.should_stop() {
            return WalkOutcome::Cancelled;
          }
          if !context.admit(&entry_path) {
            return WalkOutcome::Cancelled;
          }
          scan_path(
            &entry_path,
            &current_stack,
            NodeState {
              depth: if is_entry_dir {
                state.depth + 1
              } else {
                state.depth
              },
              ignored: is_ignored,
              collapsed: collapse_child,
            },
            context,
          )
        })
        .collect::<Vec<_>>();

      if outcomes
        .iter()
        .any(|outcome| matches!(outcome, WalkOutcome::Cancelled))
      {
        return WalkOutcome::Cancelled;
      }
      let mut children = Vec::new();
      for outcome in outcomes {
        match outcome {
          WalkOutcome::Completed(child) => children.push(child),
          WalkOutcome::Skipped => {}
          WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
          WalkOutcome::Failed(error) => return WalkOutcome::Failed(error),
        }
      }
      children
    }
    Err(_) => vec![],
  };

  let children_size = children.iter().map(|child| child.size).sum::<u64>();

  context.complete();
  WalkOutcome::Completed(ScanNode {
    name: display_name(path, options.full_path),
    path: path.to_path_buf(),
    size: own_size.saturating_add(children_size),
    children,
    depth: state.depth,
    ignored: state.ignored,
    collapsed: state.collapsed,
  })
}

fn summarize_path(
  path: &Path,
  seen_inodes: &SeenInodes,
  seen_dirs: &SeenInodes,
  follow_symlinks: bool,
) -> u64 {
  let metadata = match std::fs::symlink_metadata(path) {
    Ok(metadata) => match effective_metadata(path, metadata, follow_symlinks) {
      Some(metadata) => metadata,
      None => return 0,
    },
    Err(_) => return 0,
  };
  let own_size = unique_allocated_size(path, &metadata, seen_inodes).unwrap_or(0);

  if metadata.is_dir() {
    if follow_symlinks && !mark_dir_visited(path, &metadata, seen_dirs) {
      return 0;
    }
    own_size + summarize_dir_children(path, seen_inodes, seen_dirs, follow_symlinks)
  } else {
    own_size
  }
}

fn summarize_path_cooperative(path: &Path, context: &WalkContext<'_>) -> WalkOutcome<u64> {
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  context.visit();

  context.hook.before_metadata(path);
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  let follow_symlinks = context.options.follow_symlinks;
  let metadata_result = std::fs::symlink_metadata(path)
    .ok()
    .and_then(|metadata| effective_metadata(path, metadata, follow_symlinks));
  context.hook.after_metadata(path);
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  let metadata = match metadata_result {
    Some(metadata) => metadata,
    None => {
      context.complete();
      return WalkOutcome::Skipped;
    }
  };
  let own_size = match unique_allocated_size_cooperative(path, &metadata, context) {
    WalkOutcome::Completed(size) => size,
    WalkOutcome::Skipped => {
      context.complete();
      return WalkOutcome::Skipped;
    }
    WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
    WalkOutcome::Failed(error) => return WalkOutcome::Failed(error),
  };
  let is_dir = metadata.is_dir();
  if is_dir && follow_symlinks && !mark_dir_visited(path, &metadata, &context.seen_dirs) {
    context.complete();
    return WalkOutcome::Skipped;
  }
  context.count_bytes(is_dir, own_size);

  let size = if is_dir {
    match summarize_dir_children_cooperative(path, context) {
      WalkOutcome::Completed(children_size) => own_size.saturating_add(children_size),
      WalkOutcome::Skipped => own_size,
      WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
      WalkOutcome::Failed(error) => return WalkOutcome::Failed(error),
    }
  } else {
    own_size
  };
  context.complete();
  WalkOutcome::Completed(size)
}

fn append_gitignore(path: &Path, ignore_stack: &[Arc<Gitignore>]) -> IgnoreStack {
  let gitignore_path = path.join(".gitignore");
  if !gitignore_path.exists() {
    return ignore_stack.to_vec();
  }

  let mut builder = GitignoreBuilder::new(path);
  let _ = builder.add(&gitignore_path);

  match builder.build() {
    Ok(gitignore) => {
      let mut next = ignore_stack.to_vec();
      next.push(Arc::new(gitignore));
      next
    }
    Err(_) => ignore_stack.to_vec(),
  }
}

fn is_gitignored(path: &Path, is_dir: bool, ignore_stack: &[Arc<Gitignore>]) -> bool {
  let mut ignored = false;

  for gitignore in ignore_stack {
    let matched = gitignore.matched(path, is_dir);
    if matched.is_ignore() {
      ignored = true;
    } else if matched.is_whitelist() {
      ignored = false;
    }
  }

  ignored
}

fn summarize_dir_children(
  path: &Path,
  seen_inodes: &SeenInodes,
  seen_dirs: &SeenInodes,
  follow_symlinks: bool,
) -> u64 {
  match std::fs::read_dir(path) {
    Ok(entries) => entries
      .par_bridge()
      .filter_map(|entry| {
        let entry = entry.ok()?;
        let entry_path = entry.path();
        let metadata = std::fs::symlink_metadata(&entry_path).ok()?;
        let metadata = effective_metadata(&entry_path, metadata, follow_symlinks)?;
        let own_size = unique_allocated_size(&entry_path, &metadata, seen_inodes)?;

        if metadata.is_dir() {
          if follow_symlinks && !mark_dir_visited(&entry_path, &metadata, seen_dirs) {
            return None;
          }
          Some(
            own_size + summarize_dir_children(&entry_path, seen_inodes, seen_dirs, follow_symlinks),
          )
        } else {
          Some(own_size)
        }
      })
      .sum(),
    Err(_) => 0,
  }
}

fn summarize_dir_children_cooperative(path: &Path, context: &WalkContext<'_>) -> WalkOutcome<u64> {
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  let entries = std::fs::read_dir(path);
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }
  let (entries, _staging) = match entries {
    Ok(entries) => match context.stage_entries(entries) {
      Some(staged) => staged,
      None => return WalkOutcome::Cancelled,
    },
    Err(_) => return WalkOutcome::Completed(0),
  };
  context.hook.after_enumeration(path);
  if context.should_stop() {
    return WalkOutcome::Cancelled;
  }

  let outcomes = entries
    .into_par_iter()
    .map(|entry| {
      if context.should_stop() {
        return WalkOutcome::Cancelled;
      }
      let entry = match entry {
        Ok(entry) => entry,
        Err(_) => return WalkOutcome::Skipped,
      };
      let entry_path = entry.path();
      context.hook.before_collapsed_entry(&entry_path);
      context.hook.before_admission(&entry_path);
      if context.should_stop() {
        return WalkOutcome::Cancelled;
      }
      if !context.admit(&entry_path) {
        return WalkOutcome::Cancelled;
      }
      summarize_path_cooperative(&entry_path, context)
    })
    .collect::<Vec<_>>();

  if outcomes
    .iter()
    .any(|outcome| matches!(outcome, WalkOutcome::Cancelled))
  {
    return WalkOutcome::Cancelled;
  }

  let mut total = 0_u64;
  for outcome in outcomes {
    match outcome {
      WalkOutcome::Completed(size) => total = total.saturating_add(size),
      WalkOutcome::Skipped => {}
      WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
      WalkOutcome::Failed(error) => return WalkOutcome::Failed(error),
    }
  }
  WalkOutcome::Completed(total)
}

fn display_name(path: &Path, full_path: bool) -> String {
  if full_path {
    return path.to_string_lossy().to_string();
  }

  path
    .file_name()
    .map(|name| name.to_string_lossy().to_string())
    .unwrap_or_else(|| path.to_string_lossy().to_string())
}

fn is_hidden(path: &Path) -> bool {
  path
    .file_name()
    .and_then(|name| name.to_str())
    .is_some_and(|name| name.starts_with('.'))
}

fn unique_allocated_size(
  path: &Path,
  metadata: &std::fs::Metadata,
  seen_inodes: &SeenInodes,
) -> Option<u64> {
  if let Some(key) = inode_key(path, metadata) {
    let mut seen = seen_inodes.lock().ok()?;
    if !seen.insert(key) {
      return None;
    }
  }

  Some(allocated_size(metadata))
}

fn unique_allocated_size_cooperative(
  path: &Path,
  metadata: &std::fs::Metadata,
  context: &WalkContext<'_>,
) -> WalkOutcome<u64> {
  if let Some(key) = inode_key(path, metadata) {
    let mut seen = match context.seen_inodes.lock() {
      Ok(seen) => seen,
      Err(_) => {
        return WalkOutcome::Failed(ScanError {
          message: "scan inode state was poisoned".to_string(),
        });
      }
    };
    context.hook.before_inode_mutation(path);
    if context.should_stop() {
      return WalkOutcome::Cancelled;
    }
    if !seen.insert(key) {
      return WalkOutcome::Skipped;
    }
    context.hook.after_inode_mutation(path);
  }

  WalkOutcome::Completed(allocated_size(metadata))
}

#[cfg(unix)]
fn inode_key(_path: &Path, metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
  use std::os::unix::fs::MetadataExt;

  Some((metadata.ino(), metadata.dev()))
}

#[cfg(windows)]
fn inode_key(path: &Path, metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
  use std::mem::MaybeUninit;
  use std::os::windows::io::AsRawHandle;
  use windows_sys::Win32::Foundation::HANDLE;
  use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
  };

  if metadata.is_dir() {
    return None;
  }

  let file = std::fs::File::open(path).ok()?;
  let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
  let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, info.as_mut_ptr()) };
  if ok == 0 {
    return None;
  }

  let info = unsafe { info.assume_init() };
  let file_index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
  Some((file_index, info.dwVolumeSerialNumber as u64))
}

#[cfg(not(any(unix, windows)))]
fn inode_key(_path: &Path, _metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
  None
}

#[cfg(unix)]
fn allocated_size(metadata: &std::fs::Metadata) -> u64 {
  use std::os::unix::fs::MetadataExt;

  metadata.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
fn allocated_size(metadata: &std::fs::Metadata) -> u64 {
  metadata.len()
}

#[cfg(test)]
mod tests;
