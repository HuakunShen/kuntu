//! Live change source for KU-5a (macOS, FSEvents) and KU-5b (Linux, inotify).
//!
//! Both come through `notify`, which picks the platform backend. Each event
//! becomes a `Directory` scope on the entry's parent. Reconcile reads the disk, so
//! the event never has to say what changed. The source keeps no persisted
//! position: after a restart it reports a gap, and the root is rebuilt.
//!
//! Degradation (design 8.7): a watch that cannot cover the whole tree (for
//! example the inotify watch limit) is reported as lossy, not as a complete watch.
use super::*;
use crate::incremental::{
  ChangeBatch, ChangeSource, DirtyScope, Resume, SourceCaps, SourceIdentity, StoredCursor,
  DIRTY_OVERFLOW_LIMIT,
};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Events beyond this in one batch are treated as an overflow, not stored one by one.
const MAX_EVENTS_PER_BATCH: usize = DIRTY_OVERFLOW_LIMIT * 4;

pub struct WatchSource {
  /// Root as the platform reports paths (FSEvents uses canonical paths).
  canonical_root: PathBuf,
  /// Root as the index stores it.
  root: PathBuf,
  identity: SourceIdentity,
  events: Receiver<notify::Result<Event>>,
  _watcher: RecommendedWatcher,
  /// Why the watch does not cover the whole tree. Stays set for the watch's lifetime.
  degraded: Option<String>,
  /// Whether the lossy batch for `degraded` has been handed out.
  degraded_reported: bool,
}

impl WatchSource {
  /// Starts a recursive watch. A watch that hits a platform limit still starts,
  /// but its first batch is lossy so the root is reconciled in full.
  pub fn start(root: &Path) -> Result<Self> {
    let canonical_root = std::fs::canonicalize(root)?;
    let (tx, events) = channel();
    let mut watcher =
      notify::recommended_watcher(tx).map_err(|e| std::io::Error::other(e.to_string()))?;
    let mut degraded = None;
    match watcher.watch(&canonical_root, RecursiveMode::Recursive) {
      Ok(()) => {}
      Err(error) if matches!(error.kind, notify::ErrorKind::MaxFilesWatch) => {
        degraded = Some(format!(
          "watch limit reached, tree only partly watched: {error}"
        ));
      }
      Err(error) => return Err(std::io::Error::other(error.to_string()).into()),
    }
    let identity = SourceIdentity {
      backend: if cfg!(target_os = "macos") {
        "fsevents".to_string()
      } else {
        "inotify".to_string()
      },
      volume_id: root_device(&canonical_root),
      journal_id: None,
    };
    Ok(Self {
      canonical_root,
      root: root.to_path_buf(),
      identity,
      events,
      _watcher: watcher,
      degraded,
      degraded_reported: false,
    })
  }

  /// `Some(reason)` while the watch does not cover the whole tree.
  pub fn degraded(&self) -> Option<&str> {
    self.degraded.as_deref()
  }

  /// Maps a platform path to a scope on the index's root path.
  fn scope_for(&self, path: &Path) -> Option<DirtyScope> {
    let relative = path.strip_prefix(&self.canonical_root).ok()?;
    let mapped = self.root.join(relative);
    if relative.as_os_str().is_empty() {
      return Some(DirtyScope::Directory(self.root.clone()));
    }
    let parent = mapped.parent().unwrap_or(&self.root).to_path_buf();
    Some(DirtyScope::Directory(parent))
  }
}

#[cfg(unix)]
fn root_device(root: &Path) -> String {
  use std::os::unix::fs::MetadataExt;
  std::fs::symlink_metadata(root)
    .map(|m| m.dev().to_string())
    .unwrap_or_default()
}

#[cfg(not(unix))]
fn root_device(_root: &Path) -> String {
  String::new()
}

impl ChangeSource for WatchSource {
  fn identity(&self) -> SourceIdentity {
    self.identity.clone()
  }

  fn capabilities(&self) -> SourceCaps {
    SourceCaps {
      persistent_cursor: false,
      reports_names: true,
      recursive: true,
    }
  }

  fn resume(&mut self, _root: &Path, _from: Option<&StoredCursor>) -> Result<Resume> {
    Ok(Resume::Gap(
      "live watch keeps no persisted position".to_string(),
    ))
  }

  fn next_batch(&mut self, deadline: Instant) -> Result<Option<ChangeBatch>> {
    if let (Some(reason), false) = (&self.degraded, self.degraded_reported) {
      self.degraded_reported = true;
      return Ok(Some(ChangeBatch {
        scopes: vec![DirtyScope::WholeRoot],
        cursor: None,
        lossy: Some(reason.clone()),
      }));
    }
    let mut scopes = Vec::new();
    let mut lossy: Option<String> = None;
    let mut seen = 0usize;
    loop {
      let remaining = deadline.saturating_duration_since(Instant::now());
      match self.events.recv_timeout(remaining) {
        Ok(Ok(event)) => {
          seen += 1;
          if seen > MAX_EVENTS_PER_BATCH {
            lossy = Some("event burst exceeded the batch bound".to_string());
            break;
          }
          if event.need_rescan() {
            lossy = Some("backend asked for a rescan".to_string());
          }
          if matches!(event.kind, EventKind::Access(_)) {
            continue;
          }
          for path in &event.paths {
            if let Some(scope) = self.scope_for(path) {
              scopes.push(scope);
            }
          }
        }
        Ok(Err(error)) => {
          lossy = Some(format!("watch error: {error}"));
        }
        Err(RecvTimeoutError::Timeout) => break,
        Err(RecvTimeoutError::Disconnected) => {
          lossy = Some("watch channel closed".to_string());
          break;
        }
      }
    }
    if lossy.is_some() {
      return Ok(Some(ChangeBatch {
        scopes: vec![DirtyScope::WholeRoot],
        cursor: None,
        lossy,
      }));
    }
    if scopes.is_empty() {
      return Ok(None);
    }
    scopes.sort_by_key(|scope| match scope {
      DirtyScope::Directory(path) | DirtyScope::Subtree(path) => path.clone(),
      DirtyScope::WholeRoot => PathBuf::new(),
    });
    scopes.dedup();
    Ok(Some(ChangeBatch {
      scopes,
      cursor: None,
      lossy: None,
    }))
  }
}

impl KuntuIndex {
  pub(crate) fn live_sync_watched(
    &mut self,
    config: &SearchConfig,
    duration: Duration,
  ) -> Result<LiveSyncStats> {
    let roots: Vec<SearchRoot> = config
      .roots
      .iter()
      .filter(|root| root.enabled)
      .cloned()
      .collect();
    let mut stats = LiveSyncStats {
      roots: roots.len(),
      ..LiveSyncStats::default()
    };
    // Start every watch before resuming, so a change made during the resume is not missed.
    let mut sources = Vec::with_capacity(roots.len());
    let mut generations = Vec::with_capacity(roots.len());
    for root in &roots {
      let mut source = WatchSource::start(&root.path)?;
      match self.resume_source(root, &mut source)? {
        Resume::Continued => {}
        Resume::Gap(reason) => stats
          .gaps
          .push(format!("{}: {reason}", root.path.display())),
      }
      if let Some(reason) = source.degraded() {
        stats
          .degraded
          .push(format!("{}: {reason}", root.path.display()));
      }
      // The epoch this run's batches belong to. Older batches cannot move the position.
      generations.push(self.current_generation(root)?);
      sources.push((root.clone(), source));
    }
    let deadline = std::time::Instant::now() + duration;
    // Holes are retried about once a second, not on every pass.
    let mut next_retry = std::time::Instant::now();
    loop {
      for ((root, source), generation) in sources.iter_mut().zip(generations.iter()) {
        stats.batches += self.pump_source_at(root, source, *generation)?;
      }
      if std::time::Instant::now() >= next_retry {
        stats.holes_retried += self.retry_holes()?;
        next_retry = std::time::Instant::now() + Duration::from_secs(1);
      }
      let step = self.reconcile_pending(usize::MAX)?;
      stats.scopes_reconciled += step.processed;
      stats.writes += step.writes;
      stats.full_rebuilds += step.full_rebuilds;
      stats.scanned += step.scanned;
      stats.holes += step.holes;
      stats.wal_frames_peak = stats.wal_frames_peak.max(step.wal_frames);
      if std::time::Instant::now() >= deadline {
        break;
      }
    }
    Ok(stats)
  }
}

/// Roots kept live by a writer. Owned by the writer's own loop, so the watchers
/// share its lease. Dropping it stops the watchers.
pub(crate) struct LiveRoots {
  sources: Vec<(SearchRoot, WatchSource, i64)>,
  next_retry: std::time::Instant,
}

impl LiveRoots {
  /// Registers each enabled root for this writer, starts its watch, and resumes from the stored position.
  pub(crate) fn start(index: &mut KuntuIndex, roots: &[SearchRoot]) -> Result<Self> {
    let mut sources = Vec::new();
    for root in roots.iter().filter(|root| root.enabled) {
      index.register_root(root)?;
      let mut source = WatchSource::start(&root.path)?;
      index.resume_source(root, &mut source)?;
      let generation = index.current_generation(root)?;
      sources.push((root.clone(), source, generation));
    }
    Ok(Self {
      sources,
      next_retry: std::time::Instant::now(),
    })
  }

  /// One step of the writer loop: take ready events, retry holes about once a second, and reconcile up to `budget` scopes.
  pub(crate) fn tick(&mut self, index: &mut KuntuIndex, budget: usize) -> Result<ReconcileStats> {
    for (root, source, generation) in self.sources.iter_mut() {
      index.pump_source_at(root, source, *generation)?;
    }
    if std::time::Instant::now() >= self.next_retry {
      index.retry_holes()?;
      self.next_retry = std::time::Instant::now() + Duration::from_secs(1);
    }
    index.reconcile_pending(budget)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::incremental::tests::{drain, fresh_snapshot, temp_dir};
  use std::fs;
  use std::time::Duration;

  #[test]
  fn events_map_to_the_parent_directory_on_the_index_root() {
    let root = temp_dir("watch-map");
    fs::create_dir_all(root.join("a")).unwrap();
    let config = SearchConfig {
      roots: vec![SearchRoot::new(&root)],
    };
    let index_root = config.roots[0].path.clone();
    let source = WatchSource::start(&index_root).unwrap();
    let canonical = source.canonical_root.clone();
    let mapped = source.scope_for(&canonical.join("a").join("file.md"));
    let root_scope = source.scope_for(&canonical);
    fs::remove_dir_all(&root).unwrap();

    assert_eq!(mapped, Some(DirtyScope::Directory(index_root.join("a"))));
    assert_eq!(root_scope, Some(DirtyScope::Directory(index_root.clone())));
    assert_eq!(source.scope_for(Path::new("/elsewhere/file")), None);
  }

  #[test]
  fn live_sync_applies_changes_made_while_it_runs() {
    let root = temp_dir("live-sync");
    fs::create_dir_all(root.join("keep")).unwrap();
    fs::write(root.join("keep/old.md"), "old\n").unwrap();
    fs::write(root.join("gone.md"), "gone\n").unwrap();
    let config = SearchConfig {
      roots: vec![SearchRoot::new(&root)],
    };
    let index_root = config.roots[0].path.clone();
    let mutator_root = index_root.clone();
    let mutator = std::thread::spawn(move || {
      std::thread::sleep(Duration::from_millis(800));
      fs::create_dir_all(mutator_root.join("fresh")).unwrap();
      fs::write(mutator_root.join("fresh/new.md"), "new\n").unwrap();
      fs::remove_file(mutator_root.join("gone.md")).unwrap();
      fs::write(mutator_root.join("keep/old.md"), "old, now longer\n").unwrap();
    });
    let mut index = KuntuIndex::open_memory().unwrap();
    let stats = index.live_sync(&config, Duration::from_secs(4)).unwrap();
    mutator.join().unwrap();
    // A final pass catches anything delivered at the very end of the window.
    drain(&mut index);
    let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
    fs::remove_dir_all(&root).unwrap();

    assert_eq!(stats.roots, 1);
    assert_eq!(stats.gaps.len(), 1);
    assert!(matches, "live sync did not converge: {stats:?}");
  }

  #[test]
  fn live_events_converge_to_a_full_rebuild() {
    let root = temp_dir("watch-live");
    fs::create_dir_all(root.join("keep")).unwrap();
    fs::create_dir_all(root.join("move")).unwrap();
    fs::write(root.join("keep/old.md"), "old\n").unwrap();
    fs::write(root.join("gone.md"), "gone\n").unwrap();
    fs::write(root.join("move/src.md"), "src\n").unwrap();
    let config = SearchConfig {
      roots: vec![SearchRoot::new(&root)],
    };
    let index_root = config.roots[0].path.clone();
    let mut index = KuntuIndex::open_memory().unwrap();
    index.rebuild(&config).unwrap();
    let mut source = WatchSource::start(&index_root).unwrap();
    assert!(source.degraded().is_none());
    // Give the backend a moment to start delivering events before the changes.
    std::thread::sleep(Duration::from_millis(500));

    fs::create_dir_all(index_root.join("fresh")).unwrap();
    fs::write(index_root.join("fresh/new.md"), "new\n").unwrap();
    fs::rename(
      index_root.join("move/src.md"),
      index_root.join("keep/moved.md"),
    )
    .unwrap();
    fs::remove_file(index_root.join("gone.md")).unwrap();
    fs::write(index_root.join("keep/old.md"), "old, now longer\n").unwrap();

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut converged = false;
    while std::time::Instant::now() < deadline {
      index.pump_source(&config.roots[0], &mut source).unwrap();
      drain(&mut index);
      if index.snapshot().unwrap() == fresh_snapshot(&config) {
        converged = true;
        break;
      }
    }
    fs::remove_dir_all(&root).unwrap();
    assert!(converged, "live events never converged to a full rebuild");
  }

  #[test]
  fn a_partial_watch_reports_one_lossy_root_batch_and_the_engine_rebuilds() {
    let root = temp_dir("watch-degraded");
    fs::create_dir_all(root.join("a")).unwrap();
    fs::write(root.join("a/file.md"), "x\n").unwrap();
    let config = SearchConfig {
      roots: vec![SearchRoot::new(&root)],
    };
    let index_root = config.roots[0].path.clone();
    let mut index = KuntuIndex::open_memory().unwrap();
    index.rebuild(&config).unwrap();
    let mut source = WatchSource::start(&index_root).unwrap();
    // Stand-in for a watch that hit the platform limit at registration.
    source.degraded = Some("watch limit reached, tree only partly watched".to_string());
    let batch = source
      .next_batch(Instant::now() + Duration::from_millis(50))
      .unwrap()
      .expect("a degraded watch reports at once");
    index
      .ingest_batch(&config.roots[0], &source.identity(), batch)
      .unwrap();
    let pending = index.pending(&config.roots[0]).unwrap();
    let stats = drain(&mut index);
    let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
    fs::remove_dir_all(&root).unwrap();

    assert!(pending.whole_root);
    assert_eq!(stats.full_rebuilds, 1);
    assert!(matches);
    // Still partial: the status must not claim a complete watch after the report.
    assert!(source.degraded().is_some());
  }
}
