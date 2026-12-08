//! KU-5 engine: change sources, dirty scopes and single-writer incremental
//! reconciliation (design 2026-12-02, sections 2 and 8).
//!
//! A change source only says which directories may have changed. Reconcile
//! reads the disk for exactly those directories and writes only the rows that
//! differ. Every scope runs in its own transaction, together with its queue
//! row removal and the queuing of its follow-up scopes, so a crash leaves the
//! queue consistent and replaying a scope is idempotent.
use super::*;
use kuntu_core::PathPolicy;
use rusqlite::OptionalExtension;
use std::path::{Component, MAIN_SEPARATOR};

/// More pending scopes than this for one root collapse into one `WholeRoot`.
pub const DIRTY_OVERFLOW_LIMIT: usize = 2_000;

const REASON_DIRECTORY: &str = "D";
const REASON_SUBTREE: &str = "S";
const REASON_WHOLE_ROOT: &str = "W";

/// What a change event asks the engine to re-check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirtyScope {
  /// Re-list this directory's direct children. Subdirectories are visited only when they changed.
  Directory(PathBuf),
  /// Re-list this directory and every directory under it.
  Subtree(PathBuf),
  /// Rebuild the whole root. Used for overflow, lost events and untrusted sources.
  WholeRoot,
}

/// Identifies the change journal a stored position belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceIdentity {
  pub backend: String,
  pub volume_id: String,
  pub journal_id: Option<String>,
}

/// A source position stored with the root (`watch_state`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCursor {
  pub identity: SourceIdentity,
  /// `None` means the source cannot resume from here.
  pub position: Option<String>,
  /// Source epoch. A reset or an identity change starts a new one; a batch from an
  /// older epoch may queue directories but cannot move the position (design 9.1).
  pub generation: i64,
}

/// What the index has queued, and whether it has caught up (design 9.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freshness {
  /// Position the source has enqueued up to (not the same as caught up).
  pub enqueued_position: Option<String>,
  pub caught_up: bool,
  pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceCaps {
  /// Can resume from a stored position after a restart.
  pub persistent_cursor: bool,
  /// Reports file names, not only directories.
  pub reports_names: bool,
  /// One registration covers the whole tree.
  pub recursive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resume {
  Continued,
  /// The stored position cannot be trusted; the caller must rebuild the root.
  Gap(String),
}

/// One batch from a source. `lossy` is the trust signal: `Some` means events may have been lost.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeBatch {
  pub scopes: Vec<DirtyScope>,
  /// New position, stored in the same transaction as `scopes`.
  pub cursor: Option<String>,
  pub lossy: Option<String>,
}

/// A platform change source (FSEvents, USN, inotify in KU-5a/b/c). Sources
/// run inside the writer process and never write rows themselves.
pub trait ChangeSource {
  fn identity(&self) -> SourceIdentity;
  fn capabilities(&self) -> SourceCaps;
  fn resume(&mut self, root: &Path, from: Option<&StoredCursor>) -> Result<Resume>;
  fn next_batch(&mut self, deadline: std::time::Instant) -> Result<Option<ChangeBatch>>;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EnqueueStats {
  /// The queue collapsed into one `WholeRoot` scope.
  pub collapsed_to_root: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PendingStats {
  pub scopes: usize,
  /// Sequence number of the oldest pending scope (lower is older).
  pub oldest_seq: Option<i64>,
  pub whole_root: bool,
}

/// Totals from one `live_sync` run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveSyncStats {
  pub roots: usize,
  pub batches: usize,
  pub scopes_reconciled: usize,
  pub writes: usize,
  pub full_rebuilds: usize,
  /// Directory entries read from disk during the run.
  pub scanned: usize,
  /// Scopes that could not be read and were queued as holes during the run.
  pub holes: usize,
  /// Holes re-queued for another attempt during the run.
  pub holes_retried: usize,
  /// Largest WAL frame count seen after a pass during the run.
  pub wal_frames_peak: usize,
  /// Why a root started from a rebuild instead of a resumed position.
  pub gaps: Vec<String>,
  /// Why a root's watch covers only part of its tree.
  pub degraded: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReconcileStats {
  pub processed: usize,
  pub writes: usize,
  pub full_rebuilds: usize,
  /// Directory entries read from disk (the per-pass scan size).
  pub scanned: usize,
  /// Scopes that could not be read and were queued again as holes.
  pub holes: usize,
  /// WAL frames still in the log after a passive checkpoint: a proxy for write volume since the last checkpoint.
  pub wal_frames: usize,
  pub remaining: usize,
}

#[derive(Debug, Clone, Copy, Default)]
struct ScopeOutcome {
  writes: usize,
  scanned: usize,
  holes: usize,
  full_rebuild: bool,
}

enum Chain {
  Present,
  /// Something on the way to the scope is missing. Its parent must be re-listed.
  Vanished,
  /// Not a safe place to read: a symlink, an excluded path or an unreadable entry.
  Untrusted,
}

/// Wire form of a `dirty` request: `{"root": path, "scopes": [[kind, path], ...]}`
/// with kind `D`, `S` or `W`.
pub(crate) fn dirty_payload_encode(root: &SearchRoot, scopes: &[DirtyScope]) -> String {
  let scopes: Vec<serde_json::Value> = scopes
    .iter()
    .map(|scope| {
      let (kind, path) = match scope {
        DirtyScope::Directory(path) => (REASON_DIRECTORY, path.to_string_lossy().into_owned()),
        DirtyScope::Subtree(path) => (REASON_SUBTREE, path.to_string_lossy().into_owned()),
        DirtyScope::WholeRoot => (REASON_WHOLE_ROOT, String::new()),
      };
      serde_json::json!([kind, path])
    })
    .collect();
  serde_json::json!({"root": root.path.to_string_lossy(), "scopes": scopes}).to_string()
}

/// Parses a `dirty` request. Unknown scope kinds are dropped.
pub(crate) fn dirty_payload_decode(payload: &str) -> Result<(PathBuf, Vec<DirtyScope>)> {
  let value: serde_json::Value =
    serde_json::from_str(payload).map_err(|e| std::io::Error::other(e.to_string()))?;
  let root = PathBuf::from(value["root"].as_str().unwrap_or_default());
  let scopes = value["scopes"]
    .as_array()
    .map(|items| {
      items
        .iter()
        .filter_map(|item| {
          let kind = item.get(0)?.as_str()?;
          let path = item.get(1)?.as_str()?;
          match kind {
            REASON_DIRECTORY => Some(DirtyScope::Directory(PathBuf::from(path))),
            REASON_SUBTREE => Some(DirtyScope::Subtree(PathBuf::from(path))),
            REASON_WHOLE_ROOT => Some(DirtyScope::WholeRoot),
            _ => None,
          }
        })
        .collect()
    })
    .unwrap_or_default();
  Ok((root, scopes))
}

struct DiskChild {
  entry: kuntu_crawler::CrawledEntry,
  ident: Option<i64>,
}

impl KuntuIndex {
  /// Queues scopes and, when given, the source position in one transaction.
  /// Requires the writer lease.
  ///
  /// A scope with a `..` component, or one that is not under `root`, fails the
  /// whole call with `InvalidInput` and nothing is queued or stored.
  pub fn enqueue_dirty(
    &mut self,
    root: &SearchRoot,
    scopes: &[DirtyScope],
    cursor: Option<&StoredCursor>,
  ) -> Result<EnqueueStats> {
    self.check_cancelled()?;
    let scopes = checked_scopes(&root.path, scopes)?;
    self.ensure_lease()?;
    let root_id = self.engine_root_id(root)?;
    let tx = self.conn.begin_writer_txn(false)?;
    let mut stats = EnqueueStats::default();
    for scope in &scopes {
      if queue_scope(&tx.conn.raw, root_id, scope)? {
        stats.collapsed_to_root = true;
      }
    }
    if let Some(cursor) = cursor {
      store_cursor(&tx.conn.raw, root_id, cursor)?;
    }
    block_on(tx.commit())?;
    Ok(stats)
  }

  /// Stores a batch from a source. Identity mismatch and lossy batches become
  /// `WholeRoot`, and the stored position is reset in the same transaction.
  pub fn ingest_batch(
    &mut self,
    root: &SearchRoot,
    identity: &SourceIdentity,
    batch: ChangeBatch,
  ) -> Result<EnqueueStats> {
    let generation = self.current_generation(root)?;
    self.ingest_batch_in_generation(root, identity, generation, batch)
  }

  /// The source epoch a root is currently on (0 when never watched).
  pub fn current_generation(&self, root: &SearchRoot) -> Result<i64> {
    Ok(
      self
        .stored_cursor(root)?
        .map_or(0, |stored| stored.generation),
    )
  }

  /// Stores a batch from the source epoch `generation`. A batch from an older
  /// epoch still queues its directories, but leaves the stored position alone.
  pub fn ingest_batch_in_generation(
    &mut self,
    root: &SearchRoot,
    identity: &SourceIdentity,
    generation: i64,
    batch: ChangeBatch,
  ) -> Result<EnqueueStats> {
    let stored = self.stored_cursor(root)?;
    let current = stored.as_ref().map_or(0, |stored| stored.generation);
    let identity_changed = stored
      .as_ref()
      .is_some_and(|stored| stored.identity != *identity);
    let reset = batch.lossy.is_some() || identity_changed;
    let stale = generation != current && !reset;
    let (scopes, position, next_generation) = if reset {
      (vec![DirtyScope::WholeRoot], None, current + 1)
    } else if stale {
      (
        batch.scopes,
        stored.as_ref().and_then(|stored| stored.position.clone()),
        current,
      )
    } else {
      (batch.scopes, batch.cursor, current)
    };
    self.enqueue_dirty(
      root,
      &scopes,
      Some(&StoredCursor {
        identity: identity.clone(),
        position,
        generation: next_generation,
      }),
    )
  }

  /// Decides whether a source can continue from the stored position. A gap
  /// queues a `WholeRoot` scope so no change is lost.
  pub fn resume_source(
    &mut self,
    root: &SearchRoot,
    source: &mut dyn ChangeSource,
  ) -> Result<Resume> {
    let stored = self.stored_cursor(root)?;
    let identity = source.identity();
    let verdict = if !source.capabilities().persistent_cursor {
      Resume::Gap("source has no persistent cursor".to_string())
    } else if stored.as_ref().is_some_and(|s| s.identity != identity) {
      Resume::Gap("source identity changed".to_string())
    } else if stored.as_ref().and_then(|s| s.position.as_ref()).is_none() {
      Resume::Gap("no stored position".to_string())
    } else {
      source.resume(&root.path, stored.as_ref())?
    };
    if let Resume::Gap(_) = verdict {
      // A gap starts a new source epoch, so batches from the old one cannot move the position.
      let generation = stored.as_ref().map_or(0, |stored| stored.generation) + 1;
      self.enqueue_dirty(
        root,
        &[DirtyScope::WholeRoot],
        Some(&StoredCursor {
          identity,
          position: None,
          generation,
        }),
      )?;
    }
    Ok(verdict)
  }

  /// Ingests every batch a source has ready. Returns how many batches were stored.
  pub fn pump_source(&mut self, root: &SearchRoot, source: &mut dyn ChangeSource) -> Result<usize> {
    let generation = self.current_generation(root)?;
    self.pump_source_at(root, source, generation)
  }

  /// Like `pump_source`, for a source running in the epoch `generation`.
  pub fn pump_source_at(
    &mut self,
    root: &SearchRoot,
    source: &mut dyn ChangeSource,
    generation: i64,
  ) -> Result<usize> {
    let mut batches = 0;
    loop {
      let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
      let Some(batch) = source.next_batch(deadline)? else {
        break;
      };
      self.ingest_batch_in_generation(root, &source.identity(), generation, batch)?;
      batches += 1;
    }
    Ok(batches)
  }

  /// Processes up to `max_scopes` pending scopes, oldest first.
  pub fn reconcile_pending(&mut self, max_scopes: usize) -> Result<ReconcileStats> {
    self.ensure_lease()?;
    let mut stats = ReconcileStats::default();
    while stats.processed < max_scopes {
      self.check_cancelled()?;
      let next: Option<(i64, String, String, i64)> = self
        .conn
        .raw
        .query_row(
          "SELECT root_id,path,reason,queued_at FROM dirty_paths
           WHERE reason NOT LIKE 'H%' ORDER BY queued_at LIMIT 1",
          [],
          |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
      let Some((root_id, path, reason, seq)) = next else {
        break;
      };
      let outcome = self.process_scope(root_id, &path, &reason, seq)?;
      stats.processed += 1;
      stats.writes += outcome.writes;
      stats.scanned += outcome.scanned;
      stats.holes += outcome.holes;
      if outcome.full_rebuild {
        stats.full_rebuilds += 1;
      }
    }
    stats.remaining = self
      .conn
      .raw
      .query_row("SELECT count(*) FROM dirty_paths", [], |r| {
        r.get::<_, i64>(0)
      })? as usize;
    // Telemetry only: a failed checkpoint must not fail the reconcile.
    let (_busy, log_frames, _checkpointed): (i64, i64, i64) = self
      .conn
      .raw
      .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
      })
      .unwrap_or((0, 0, 0));
    stats.wal_frames = usize::try_from(log_frames.max(0)).unwrap_or(0);
    Ok(stats)
  }

  /// Hands dirty scopes to the writer through the `requests` table (design 8.6).
  /// Any process may call this. Too many scopes fall back to a `refresh` request.
  /// Scopes are checked as in `enqueue_dirty`.
  pub fn submit_dirty(&mut self, root: &SearchRoot, scopes: &[DirtyScope]) -> Result<i64> {
    let scopes = checked_scopes(&root.path, scopes)?;
    let (kind, payload) = if scopes.len() > DIRTY_OVERFLOW_LIMIT {
      (
        "refresh",
        serde_json::to_string(&vec![root.path.clone()])
          .map_err(|e| std::io::Error::other(e.to_string()))?,
      )
    } else {
      ("dirty", dirty_payload_encode(root, &scopes))
    };
    let tx = self.conn.begin_writer_txn(false)?;
    tx.conn.raw.execute(
      "INSERT INTO requests(kind,payload,created_by,created_at) VALUES(?1,?2,?3,?4)",
      params![kind, payload, self.consumer, unix_now()],
    )?;
    let id = tx.conn.raw.last_insert_rowid();
    block_on(tx.commit())?;
    Ok(id)
  }

  /// Applies a `dirty` request for a trusted root. Called by the writer's drain loop.
  pub(crate) fn apply_dirty_request(&mut self, root: &SearchRoot, payload: &str) -> Result<()> {
    let (_, scopes) = dirty_payload_decode(payload)?;
    self.enqueue_dirty(root, &scopes, None).map(|_| ())
  }

  /// Watches every enabled root for `duration`, reconciling each change as it arrives.
  /// Needs the writer lease. Live sources exist on macOS and Linux only.
  pub fn live_sync(
    &mut self,
    config: &SearchConfig,
    duration: std::time::Duration,
  ) -> Result<LiveSyncStats> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
      self.live_sync_watched(config, duration)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
      let _ = (config, duration);
      Err(IndexError::Io(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "live sync is not available on this platform",
      )))
    }
  }

  /// What is queued for one root.
  pub fn pending(&self, root: &SearchRoot) -> Result<PendingStats> {
    let Some(root_id) = self.find_root_id(root)? else {
      return Ok(PendingStats::default());
    };
    let (scopes, oldest_seq, whole_root): (i64, Option<i64>, i64) = self.conn.raw.query_row(
      "SELECT count(*), min(queued_at), max(CASE WHEN reason='W' THEN 1 ELSE 0 END)
       FROM dirty_paths WHERE root_id=?1",
      params![root_id],
      |r| {
        Ok((
          r.get(0)?,
          r.get(1)?,
          r.get::<_, Option<i64>>(2)?.unwrap_or(0),
        ))
      },
    )?;
    Ok(PendingStats {
      scopes: scopes as usize,
      oldest_seq,
      whole_root: whole_root != 0,
    })
  }

  /// Re-queues every hole so its directory is read again (design 9.3). Returns how many.
  pub fn retry_holes(&mut self) -> Result<usize> {
    self.ensure_lease()?;
    let holes: Vec<(i64, String, String)> = {
      let mut statement = self.conn.raw.prepare(
        "SELECT root_id,path,reason FROM dirty_paths WHERE reason LIKE 'H%' ORDER BY queued_at",
      )?;
      let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
      rows
    };
    for (root_id, path, reason) in &holes {
      // The hole keeps its original kind as the second character: `H<kind>:<message>`.
      let kind = reason.chars().nth(1).unwrap_or('D').to_string();
      let seq = next_dirty_seq(&self.conn.raw)?;
      self.conn.raw.execute(
        "UPDATE dirty_paths SET reason=?3, queued_at=?4 WHERE root_id=?1 AND path=?2",
        params![root_id, path, kind, seq],
      )?;
    }
    Ok(holes.len())
  }

  /// Whether the index has caught up with the queue, and why not (design 9.2).
  /// `caught_up` means nothing is queued and no directory is a coverage hole.
  pub fn freshness(&self, root: &SearchRoot) -> Result<Freshness> {
    let stored = self.stored_cursor(root)?;
    let pending = self.pending(root)?;
    let mut reasons = Vec::new();
    let mut holes = 0usize;
    if let Some(root_id) = self.find_root_id(root)? {
      let count: i64 = self.conn.raw.query_row(
        "SELECT count(*) FROM dirty_paths WHERE root_id=?1 AND reason LIKE 'H%'",
        params![root_id],
        |r| r.get(0),
      )?;
      holes = count as usize;
      if holes > 0 {
        let (path, reason): (String, String) = self.conn.raw.query_row(
          "SELECT path,reason FROM dirty_paths WHERE root_id=?1 AND reason LIKE 'H%'
           ORDER BY queued_at LIMIT 1",
          params![root_id],
          |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let message = reason.split_once(':').map_or("", |(_, message)| message);
        // A revoked permission is reported as such, apart from a transient read failure.
        let cause = if message.contains("Permission denied") {
          "permission denied"
        } else {
          "read failed"
        };
        reasons.push(format!(
          "{holes} coverage hole(s), first {path}: {cause}: {message}"
        ));
      }
    }
    if pending.whole_root {
      reasons.push("full rebuild queued".to_string());
    }
    let queued = pending.scopes.saturating_sub(holes);
    if queued > 0 {
      reasons.push(format!("{queued} directory scope(s) queued"));
    }
    Ok(Freshness {
      enqueued_position: stored.and_then(|stored| stored.position),
      caught_up: reasons.is_empty(),
      reasons,
    })
  }

  /// The position stored for a root, if any.
  pub fn stored_cursor(&self, root: &SearchRoot) -> Result<Option<StoredCursor>> {
    let Some(root_id) = self.find_root_id(root)? else {
      return Ok(None);
    };
    let row: Option<(String, String, String)> = self
      .conn
      .raw
      .query_row(
        "SELECT backend,volume_uuid,cursor FROM watch_state WHERE root_id=?1",
        params![root_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
      )
      .optional()?;
    let Some((backend, volume_id, cursor)) = row else {
      return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(&cursor).unwrap_or_default();
    Ok(Some(StoredCursor {
      identity: SourceIdentity {
        backend,
        volume_id,
        journal_id: value
          .get("journal")
          .and_then(|v| v.as_str())
          .map(str::to_string),
      },
      position: value
        .get("position")
        .and_then(|v| v.as_str())
        .map(str::to_string),
      generation: value
        .get("generation")
        .and_then(|v| v.as_i64())
        .unwrap_or(0),
    }))
  }

  fn find_root_id(&self, root: &SearchRoot) -> Result<Option<i64>> {
    Ok(
      self
        .conn
        .raw
        .query_row(
          "SELECT id FROM roots WHERE path=?1",
          params![root.path.to_string_lossy()],
          |r| r.get(0),
        )
        .optional()?,
    )
  }

  fn engine_root_id(&mut self, root: &SearchRoot) -> Result<i64> {
    if self.shared {
      Ok(self.conn.raw.query_row(
        "SELECT r.id FROM roots r JOIN root_consumers c ON c.root_id=r.id WHERE r.path=?1 AND c.consumer=?2 AND c.enabled=1",
        params![root.path.to_string_lossy(), self.consumer],
        |r| r.get(0),
      )?)
    } else {
      self.register_root(root)
    }
  }

  fn process_scope(
    &mut self,
    root_id: i64,
    path: &str,
    reason: &str,
    seq: i64,
  ) -> Result<ScopeOutcome> {
    let enabled_root: Option<String> = self
      .conn
      .raw
      .query_row(
        "SELECT path FROM roots WHERE id=?1 AND enabled=1",
        params![root_id],
        |r| r.get(0),
      )
      .optional()?;
    let Some(root_path) = enabled_root else {
      // The root is gone or disabled. Drop its queue; nothing can be re-read.
      self
        .conn
        .raw
        .execute("DELETE FROM dirty_paths WHERE root_id=?1", params![root_id])?;
      return Ok(ScopeOutcome::default());
    };
    if reason == REASON_WHOLE_ROOT {
      let config = self.index_config(root_id)?;
      let stats = self.rebuild(&config)?;
      self.conn.raw.execute(
        "DELETE FROM dirty_paths WHERE root_id=?1 AND path=?2 AND queued_at=?3",
        params![root_id, path, seq],
      )?;
      return Ok(ScopeOutcome {
        writes: stats.entries,
        scanned: stats.entries,
        holes: 0,
        full_rebuild: true,
      });
    }
    let config = self.index_config(root_id)?;
    let policy = PathPolicy::new(config.clone());
    let query = SearchQuery::new("");
    let root = PathBuf::from(&root_path);
    let scope = PathBuf::from(path);
    let parent = scope.parent().map(Path::to_path_buf);

    let tx = self.conn.begin_writer_txn(false)?;
    // Remove this scope's own queue row before queuing follow-ups, so a
    // follow-up can never be "covered" by the row it is replacing.
    tx.conn.raw.execute(
      "DELETE FROM dirty_paths WHERE root_id=?1 AND path=?2 AND queued_at=?3",
      params![root_id, path, seq],
    )?;
    // A replaced root or a changed policy makes every stored row suspect (design 8.5).
    // So does a queued path that leaves the root, stored before scopes were checked:
    // it is never read, and the rebuild drops any row it already produced.
    if path_under_root(&root, &scope).is_none() || root_changed(&tx.conn.raw, root_id, &root)? {
      collapse_to_root(&tx.conn.raw, root_id)?;
      block_on(tx.commit())?;
      return Ok(ScopeOutcome::default());
    }
    let mut outcome = ScopeOutcome::default();
    let chain = check_chain(&root, &scope, &policy, &query)?;
    let metadata = std::fs::symlink_metadata(&scope);
    let is_dir = matches!(&metadata, Ok(m) if m.is_dir());
    let allowed = policy.evaluate(&scope, Some(&query)).allowed;
    match chain {
      Chain::Untrusted => {
        mark_root_untrusted(&tx.conn.raw, root_id)?;
      }
      Chain::Vanished => match &parent {
        Some(parent) if scope != root => {
          queue_scope(
            &tx.conn.raw,
            root_id,
            &DirtyScope::Directory(parent.clone()),
          )?;
        }
        _ => mark_root_untrusted(&tx.conn.raw, root_id)?,
      },
      Chain::Present if scope == root && !is_dir => {
        mark_root_untrusted(&tx.conn.raw, root_id)?;
      }
      Chain::Present if !is_dir || !allowed => {
        // A file or a link where a directory was, or a path the policy no longer allows.
        // The parent decides whether the row goes.
        if let Some(parent) = &parent {
          if scope != root {
            queue_scope(
              &tx.conn.raw,
              root_id,
              &DirtyScope::Directory(parent.clone()),
            )?;
          }
        }
      }
      Chain::Present => {
        let gen = active_scan_gen(&tx.conn.raw, root_id)?;
        let recheck_all = reason == REASON_SUBTREE;
        outcome.writes += refresh_self_row(&tx.conn.raw, root_id, &scope, &policy, &query, gen)?;
        let children = reconcile_children(
          &tx.conn.raw,
          root_id,
          &scope,
          &policy,
          &query,
          gen,
          recheck_all,
        )?;
        outcome.writes += children.writes;
        outcome.scanned += children.scanned;
        if let Some(message) = children.hole {
          queue_hole(&tx.conn.raw, root_id, &scope, recheck_all, &message)?;
          outcome.holes += 1;
        }
      }
    }
    block_on(tx.commit())?;
    Ok(outcome)
  }
}

/// The lexically normalized form of `path` (no `.`, no repeated or trailing
/// separators) when it stays under `root`. `..` is refused outright: resolving
/// it by text is wrong behind a symlink.
fn path_under_root(root: &Path, path: &Path) -> Option<PathBuf> {
  if path.components().any(|c| c == Component::ParentDir) {
    return None;
  }
  let normalized: PathBuf = path.components().collect();
  normalized.starts_with(root).then_some(normalized)
}

/// Every scope normalized, or an error for the whole batch.
fn checked_scopes(root: &Path, scopes: &[DirtyScope]) -> Result<Vec<DirtyScope>> {
  let check = |path: &Path| {
    path_under_root(root, path).ok_or_else(|| {
      IndexError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        format!(
          "dirty scope {} is not under root {}",
          path.display(),
          root.display()
        ),
      ))
    })
  };
  scopes
    .iter()
    .map(|scope| {
      Ok(match scope {
        DirtyScope::Directory(path) => DirtyScope::Directory(check(path)?),
        DirtyScope::Subtree(path) => DirtyScope::Subtree(check(path)?),
        DirtyScope::WholeRoot => DirtyScope::WholeRoot,
      })
    })
    .collect()
}

/// Queues one scope. Returns `true` when this insert collapsed the queue into one `WholeRoot`.
/// Records a scope that could not be read. Its rows stay; the scope is retried later (design 9.3).
fn queue_hole(
  raw: &rusqlite::Connection,
  root_id: i64,
  scope: &Path,
  recheck_all: bool,
  message: &str,
) -> Result<()> {
  let kind = if recheck_all {
    REASON_SUBTREE
  } else {
    REASON_DIRECTORY
  };
  let seq = next_dirty_seq(raw)?;
  raw.execute(
    "INSERT INTO dirty_paths(root_id,path,reason,queued_at) VALUES(?1,?2,?3,?4)
     ON CONFLICT(root_id,path) DO UPDATE SET reason=excluded.reason, queued_at=excluded.queued_at",
    params![
      root_id,
      scope.to_string_lossy(),
      format!("H{kind}:{message}"),
      seq
    ],
  )?;
  Ok(())
}

fn queue_scope(raw: &rusqlite::Connection, root_id: i64, scope: &DirtyScope) -> Result<bool> {
  let (path, reason) = match scope {
    DirtyScope::WholeRoot => return collapse_to_root(raw, root_id),
    DirtyScope::Directory(path) => (path, REASON_DIRECTORY),
    DirtyScope::Subtree(path) => (path, REASON_SUBTREE),
  };
  let root_path: String = raw.query_row(
    "SELECT path FROM roots WHERE id=?1",
    params![root_id],
    |r| r.get(0),
  )?;
  if has_whole_root(raw, root_id)? {
    return Ok(false);
  }
  if !path.starts_with(&root_path) {
    return collapse_to_root(raw, root_id);
  }
  // A pending subtree covers everything under it. Refresh its sequence so it runs again after this change.
  for ancestor in path.ancestors().skip(1) {
    let ancestor = ancestor.to_string_lossy();
    let covered = raw
      .query_row(
        "SELECT 1 FROM dirty_paths WHERE root_id=?1 AND path=?2 AND reason=?3",
        params![root_id, ancestor, REASON_SUBTREE],
        |r| r.get::<_, i64>(0),
      )
      .optional()?
      .is_some();
    if covered {
      let seq = next_dirty_seq(raw)?;
      raw.execute(
        "UPDATE dirty_paths SET queued_at=?3 WHERE root_id=?1 AND path=?2",
        params![root_id, ancestor, seq],
      )?;
      return Ok(false);
    }
  }
  let seq = next_dirty_seq(raw)?;
  raw.execute(
    "INSERT INTO dirty_paths(root_id,path,reason,queued_at) VALUES(?1,?2,?3,?4)
     ON CONFLICT(root_id,path) DO UPDATE SET
       reason=CASE WHEN dirty_paths.reason='S' OR excluded.reason='S' THEN 'S' ELSE 'D' END,
       queued_at=excluded.queued_at",
    params![root_id, path.to_string_lossy(), reason, seq],
  )?;
  let pending: i64 = raw.query_row(
    "SELECT count(*) FROM dirty_paths WHERE root_id=?1",
    params![root_id],
    |r| r.get(0),
  )?;
  if pending as usize > DIRTY_OVERFLOW_LIMIT {
    return collapse_to_root(raw, root_id);
  }
  Ok(false)
}

fn collapse_to_root(raw: &rusqlite::Connection, root_id: i64) -> Result<bool> {
  if has_whole_root(raw, root_id)? {
    return Ok(false);
  }
  raw.execute("DELETE FROM dirty_paths WHERE root_id=?1", params![root_id])?;
  let root_path: String = raw.query_row(
    "SELECT path FROM roots WHERE id=?1",
    params![root_id],
    |r| r.get(0),
  )?;
  let seq = next_dirty_seq(raw)?;
  raw.execute(
    "INSERT INTO dirty_paths(root_id,path,reason,queued_at) VALUES(?1,?2,?3,?4)",
    params![root_id, root_path, REASON_WHOLE_ROOT, seq],
  )?;
  Ok(true)
}

/// Device and inode of the root directory, as text. Only unix has them.
#[cfg(unix)]
pub(crate) fn root_identity(root: &Path) -> Option<String> {
  use std::os::unix::fs::MetadataExt;
  let metadata = std::fs::symlink_metadata(root).ok()?;
  Some(format!("{}:{}", metadata.dev(), metadata.ino()))
}
#[cfg(not(unix))]
pub(crate) fn root_identity(_root: &Path) -> Option<String> {
  None
}

pub(crate) fn store_root_identity(
  raw: &rusqlite::Connection,
  root_id: i64,
  identity: &str,
) -> Result<()> {
  raw.execute(
    "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    params![format!("root_identity:{root_id}"), identity],
  )?;
  Ok(())
}

/// True when the root directory was replaced or the policy revision moved since the last full scan.
/// A root with no recorded identity records the current one and is trusted once.
fn root_changed(raw: &rusqlite::Connection, root_id: i64, root: &Path) -> Result<bool> {
  let (policy, scanned): (i64, i64) = raw.query_row(
    "SELECT policy_revision,scan_policy_revision FROM root_state WHERE root_id=?1",
    params![root_id],
    |r| Ok((r.get(0)?, r.get(1)?)),
  )?;
  if policy != scanned {
    return Ok(true);
  }
  let Some(current) = root_identity(root) else {
    return Ok(false);
  };
  let stored: Option<String> = raw
    .query_row(
      "SELECT value FROM meta WHERE key=?1",
      params![format!("root_identity:{root_id}")],
      |r| r.get(0),
    )
    .optional()?;
  match stored {
    Some(stored) => Ok(stored != current),
    None => {
      store_root_identity(raw, root_id, &current)?;
      Ok(false)
    }
  }
}

fn has_whole_root(raw: &rusqlite::Connection, root_id: i64) -> Result<bool> {
  Ok(
    raw
      .query_row(
        "SELECT 1 FROM dirty_paths WHERE root_id=?1 AND reason=?2 LIMIT 1",
        params![root_id, REASON_WHOLE_ROOT],
        |r| r.get::<_, i64>(0),
      )
      .optional()?
      .is_some(),
  )
}

fn next_dirty_seq(raw: &rusqlite::Connection) -> Result<i64> {
  raw.execute("UPDATE meta SET value=value+1 WHERE key='dirty_seq'", [])?;
  Ok(
    raw.query_row("SELECT value FROM meta WHERE key='dirty_seq'", [], |r| {
      r.get(0)
    })?,
  )
}

fn store_cursor(raw: &rusqlite::Connection, root_id: i64, cursor: &StoredCursor) -> Result<()> {
  let state = serde_json::json!({
    "journal": cursor.identity.journal_id,
    "position": cursor.position,
    "generation": cursor.generation,
  })
  .to_string();
  raw.execute(
    "INSERT INTO watch_state(root_id,backend,volume_uuid,cursor,updated_at) VALUES(?1,?2,?3,?4,?5)
     ON CONFLICT(root_id) DO UPDATE SET backend=excluded.backend,volume_uuid=excluded.volume_uuid,
       cursor=excluded.cursor,updated_at=excluded.updated_at",
    params![
      root_id,
      cursor.identity.backend,
      cursor.identity.volume_id,
      state,
      unix_now()
    ],
  )?;
  Ok(())
}

fn mark_root_untrusted(raw: &rusqlite::Connection, root_id: i64) -> Result<()> {
  raw.execute(
    "UPDATE root_state SET dirty=1 WHERE root_id=?1",
    params![root_id],
  )?;
  Ok(())
}

fn active_scan_gen(raw: &rusqlite::Connection, root_id: i64) -> Result<i64> {
  Ok(raw.query_row(
    "SELECT active_scan_gen FROM root_state WHERE root_id=?1",
    params![root_id],
    |r| r.get(0),
  )?)
}

/// The byte range `[lower, upper)` covering every path under `dir`.
fn subtree_bounds(dir: &str) -> (String, String) {
  let next = char::from(MAIN_SEPARATOR as u8 + 1);
  (format!("{dir}{MAIN_SEPARATOR}"), format!("{dir}{next}"))
}

/// Direct children of `dir`, found by seeking the unique `(root_id, path)` index:
/// one lookup per child, and each subtree is skipped with one seek. Byte order
/// keeps `a`, `a-foo`, `a/child` and `a0` apart (design 8.1).
fn direct_children(
  raw: &rusqlite::Connection,
  root_id: i64,
  dir: &str,
) -> Result<HashMap<String, KnownRow>> {
  let (prefix, upper) = subtree_bounds(dir);
  let next = char::from(MAIN_SEPARATOR as u8 + 1);
  let mut children = HashMap::new();
  let mut cursor = prefix.clone();
  loop {
    let row: Option<(String, KnownRow)> = raw
      .query_row(
        "SELECT path,id,kind,size,mtime,flags,dir_ident FROM entries
         WHERE root_id=?1 AND path>=?2 AND path<?3 ORDER BY path LIMIT 1",
        params![root_id, cursor, upper],
        |r| {
          Ok((
            r.get::<_, String>(0)?,
            KnownRow {
              id: r.get(1)?,
              kind: r.get(2)?,
              size: r.get(3)?,
              mtime: r.get(4)?,
              flags: r.get(5)?,
              dir_ident: r.get(6)?,
            },
          ))
        },
      )
      .optional()?;
    let Some((path, row)) = row else {
      break;
    };
    let rest = &path[prefix.len()..];
    match rest.find(MAIN_SEPARATOR) {
      None => {
        // Direct child. The next candidate is the immediate successor of this path.
        cursor = format!("{path}\u{0}");
        children.insert(path, row);
      }
      Some(end) => {
        // Descendant of a child. Skip that child's whole subtree.
        let child = &rest[..end];
        cursor = format!("{prefix}{child}{next}");
      }
    }
  }
  Ok(children)
}

/// Current row of one path, if stored.
fn row_at(raw: &rusqlite::Connection, root_id: i64, path: &str) -> Result<Option<KnownRow>> {
  Ok(
    raw
      .query_row(
        "SELECT id,kind,size,mtime,flags,dir_ident FROM entries WHERE root_id=?1 AND path=?2",
        params![root_id, path],
        |r| {
          Ok(KnownRow {
            id: r.get(0)?,
            kind: r.get(1)?,
            size: r.get(2)?,
            mtime: r.get(3)?,
            flags: r.get(4)?,
            dir_ident: r.get(5)?,
          })
        },
      )
      .optional()?,
  )
}

fn disk_child(path: &Path, policy: &PathPolicy, query: &SearchQuery) -> Option<DiskChild> {
  let decision = policy.evaluate(path, Some(query));
  if !decision.allowed {
    return None;
  }
  let metadata = std::fs::symlink_metadata(path).ok()?;
  Some(disk_child_from(decision, &metadata))
}

fn disk_child_from(
  decision: kuntu_core::PolicyDecision,
  metadata: &std::fs::Metadata,
) -> DiskChild {
  let kind = if metadata.is_dir() {
    EntryKind::Directory
  } else if metadata.is_file() {
    EntryKind::File
  } else {
    EntryKind::Other
  };
  let mtime = metadata
    .modified()
    .ok()
    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    .and_then(|d| i64::try_from(d.as_secs()).ok());
  DiskChild {
    ident: walk::dir_identity(metadata),
    entry: kuntu_crawler::CrawledEntry {
      path: decision.path.clone(),
      kind,
      size: metadata.is_file().then_some(metadata.len()),
      mtime,
      decision,
    },
  }
}

fn same_row(row: &KnownRow, child: &DiskChild) -> bool {
  row.matches(&child.entry, child.ident)
}

/// Upserts one entry and rebuilds its postings. Runs inside the open writer transaction.
fn upsert_entry_raw(
  raw: &rusqlite::Connection,
  root_id: i64,
  child: &DiskChild,
  gen: i64,
) -> Result<()> {
  let entry = &child.entry;
  let flags = row_flags(entry);
  raw.execute(
    "INSERT INTO entries(root_id,path,name,extension,kind,size,mtime,flags,scan_gen,dir_ident)
     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
     ON CONFLICT(root_id,path) DO UPDATE SET name=excluded.name,extension=excluded.extension,
       kind=excluded.kind,size=excluded.size,mtime=excluded.mtime,flags=excluded.flags,
       scan_gen=excluded.scan_gen,dir_ident=excluded.dir_ident",
    params![
      root_id,
      entry.path.to_string_lossy(),
      entry
        .path
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or_default(),
      entry
        .path
        .extension()
        .and_then(|v| v.to_str())
        .map(str::to_ascii_lowercase),
      kind_to_int(entry.kind),
      entry.size.and_then(|v| i64::try_from(v).ok()),
      entry.mtime,
      flags,
      gen,
      child.ident
    ],
  )?;
  let id: i64 = raw.query_row(
    "SELECT id FROM entries WHERE root_id=?1 AND path=?2",
    params![root_id, entry.path.to_string_lossy()],
    |r| r.get(0),
  )?;
  raw.execute("DELETE FROM name_postings WHERE entry_id=?1", params![id])?;
  raw.execute("DELETE FROM path_postings WHERE entry_id=?1", params![id])?;
  insert_terms_raw(raw, id, &entry.path)?;
  Ok(())
}

/// Same term rules as `insert_terms_tx`, on a raw connection.
fn insert_terms_raw(raw: &rusqlite::Connection, entry_id: i64, path: &Path) -> Result<()> {
  let name = path
    .file_name()
    .and_then(|v| v.to_str())
    .unwrap_or_default();
  let names: Vec<_> = tokenize(name)
    .into_iter()
    .chain(
      path
        .extension()
        .and_then(|v| v.to_str())
        .map(str::to_ascii_lowercase),
    )
    .collect();
  let paths: Vec<_> = path
    .parent()
    .into_iter()
    .flat_map(Path::components)
    .filter_map(|v| v.as_os_str().to_str())
    .flat_map(tokenize)
    .collect();
  for term in &names {
    raw.execute(
      "INSERT OR IGNORE INTO name_postings(term,entry_id) VALUES(?1,?2)",
      params![term, entry_id],
    )?;
  }
  for term in &paths {
    raw.execute(
      "INSERT OR IGNORE INTO path_postings(term,entry_id) VALUES(?1,?2)",
      params![term, entry_id],
    )?;
  }
  raw.execute(
    "INSERT INTO reverse_postings(entry_id,encoded) VALUES(?1,?2)
     ON CONFLICT(entry_id) DO UPDATE SET encoded=excluded.encoded",
    params![entry_id, encode_terms(&names, &paths)?],
  )?;
  Ok(())
}

/// Brings the directory's own row up to date (its mtime changes when its children change).
fn refresh_self_row(
  raw: &rusqlite::Connection,
  root_id: i64,
  dir: &Path,
  policy: &PathPolicy,
  query: &SearchQuery,
  gen: i64,
) -> Result<usize> {
  let Some(child) = disk_child(dir, policy, query) else {
    return Ok(0);
  };
  if child.entry.kind != EntryKind::Directory {
    return Ok(0);
  }
  let key = child.entry.path.to_string_lossy().into_owned();
  if matches!(row_at(raw, root_id, &key)?, Some(row) if same_row(&row, &child)) {
    return Ok(0);
  }
  upsert_entry_raw(raw, root_id, &child, gen)?;
  Ok(1)
}

/// What re-listing one directory produced.
struct ChildrenOutcome {
  writes: usize,
  scanned: usize,
  /// Something could not be read. The rows were kept and the scope is queued again as a hole.
  hole: Option<String>,
}

/// Re-lists one directory's children on disk and writes the differences.
fn reconcile_children(
  raw: &rusqlite::Connection,
  root_id: i64,
  dir: &Path,
  policy: &PathPolicy,
  query: &SearchQuery,
  gen: i64,
  recheck_all: bool,
) -> Result<ChildrenOutcome> {
  let dir_key = dir.to_string_lossy().into_owned();
  let stored = direct_children(raw, root_id, &dir_key)?;
  let mut writes = 0;
  let mut scanned = 0;
  // A name we cannot store exactly cannot be trusted for deletes (design 8.5).
  let mut deletes_allowed = true;
  let mut permanent_untrusted = false;
  let mut hole: Option<String> = None;
  let mut disk: HashMap<String, DiskChild> = HashMap::new();
  let mut follow_ups: Vec<DirtyScope> = Vec::new();
  let read = match std::fs::read_dir(dir) {
    Ok(read) => read,
    // Unreadable is not the same as empty (design 9.3): keep every row and retry later.
    Err(error) => {
      return Ok(ChildrenOutcome {
        writes: 0,
        scanned: 0,
        hole: Some(format!("list {}: {error}", dir.display())),
      })
    }
  };
  for child in read {
    scanned += 1;
    let child = match child {
      Ok(child) => child,
      Err(error) => {
        hole.get_or_insert(format!("read entry in {}: {error}", dir.display()));
        deletes_allowed = false;
        continue;
      }
    };
    let path = child.path();
    if child.file_name().to_str().is_none() {
      permanent_untrusted = true;
      deletes_allowed = false;
    }
    let decision = policy.evaluate(&path, Some(query));
    if !decision.allowed {
      continue;
    }
    let metadata = match std::fs::symlink_metadata(&path) {
      Ok(metadata) => metadata,
      Err(error) => {
        hole.get_or_insert(format!("stat {}: {error}", path.display()));
        deletes_allowed = false;
        continue;
      }
    };
    let found = disk_child_from(decision, &metadata);
    let is_dir = found.entry.kind == EntryKind::Directory;
    if found.entry.decision.sensitive {
      // Not stored, but its contents still are: re-check the subtree on every pass.
      if is_dir {
        follow_ups.push(DirtyScope::Subtree(path));
      }
      continue;
    }
    disk.insert(found.entry.path.to_string_lossy().into_owned(), found);
  }

  if deletes_allowed {
    for (key, row) in &stored {
      if disk.contains_key(key) {
        continue;
      }
      raw.execute("DELETE FROM entries WHERE id=?1", params![row.id])?;
      writes += 1;
      if row.kind == kind_to_int(EntryKind::Directory) {
        let (lower, upper) = subtree_bounds(key);
        writes += raw.execute(
          "DELETE FROM entries WHERE root_id=?1 AND path>=?2 AND path<?3",
          params![root_id, lower, upper],
        )?;
      }
    }
  }

  for (key, child) in &disk {
    let is_dir = child.entry.kind == EntryKind::Directory;
    let child_path = PathBuf::from(key);
    match stored.get(key) {
      None => {
        upsert_entry_raw(raw, root_id, child, gen)?;
        writes += 1;
        if is_dir {
          follow_ups.push(DirtyScope::Subtree(child_path));
        }
      }
      Some(row) => {
        let same_kind = row.kind == kind_to_int(child.entry.kind);
        let same_ident = row.dir_ident == child.ident;
        if !same_row(row, child) {
          upsert_entry_raw(raw, root_id, child, gen)?;
          writes += 1;
        }
        if row.kind == kind_to_int(EntryKind::Directory) && !is_dir {
          // Directory replaced by a file: its old contents go.
          let (lower, upper) = subtree_bounds(key);
          writes += raw.execute(
            "DELETE FROM entries WHERE root_id=?1 AND path>=?2 AND path<?3",
            params![root_id, lower, upper],
          )?;
        }
        if is_dir {
          if !same_kind || !same_ident || recheck_all {
            follow_ups.push(DirtyScope::Subtree(child_path));
          } else if row.mtime != child.entry.mtime {
            follow_ups.push(DirtyScope::Directory(child_path));
          }
        }
      }
    }
  }

  if permanent_untrusted {
    mark_root_untrusted(raw, root_id)?;
  }
  // Queue follow-ups after this scope's own writes; they never cover this directory.
  for scope in &follow_ups {
    queue_scope(raw, root_id, scope)?;
  }
  Ok(ChildrenOutcome {
    writes,
    scanned,
    hole,
  })
}

/// Decides whether `scope` can be read safely: each component from the root
/// down must be a real directory (no symlinks) that the policy allows.
fn check_chain(
  root: &Path,
  scope: &Path,
  policy: &PathPolicy,
  query: &SearchQuery,
) -> Result<Chain> {
  let Ok(relative) = scope.strip_prefix(root) else {
    return Ok(Chain::Untrusted);
  };
  match std::fs::symlink_metadata(root) {
    Ok(metadata) if metadata.is_dir() => {}
    Ok(_) => return Ok(Chain::Untrusted),
    Err(_) => return Ok(Chain::Untrusted),
  }
  let mut current = root.to_path_buf();
  let components: Vec<Component<'_>> = relative.components().collect();
  for (index, component) in components.iter().enumerate() {
    current.push(component);
    let is_scope = index + 1 == components.len();
    match std::fs::symlink_metadata(&current) {
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Chain::Vanished),
      Err(_) => return Ok(Chain::Untrusted),
      Ok(metadata) => {
        if is_scope {
          break;
        }
        if !metadata.is_dir() || !policy.evaluate(&current, Some(query)).allowed {
          return Ok(Chain::Untrusted);
        }
      }
    }
  }
  Ok(Chain::Present)
}

#[cfg(test)]
pub(crate) mod tests;
