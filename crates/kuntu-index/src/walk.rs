//! Cancellable snapshot walk for M2 hosts; the protected crawler stays unchanged.
use crate::Result;
use kuntu_core::{EntryKind, PathPolicy};
use kuntu_crawler::{CrawlOptions, CrawlStats, CrawledEntry};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Directory identity stored in `entries.dir_ident`. Files carry none.
#[cfg(unix)]
pub(crate) fn dir_identity(metadata: &std::fs::Metadata) -> Option<i64> {
  use std::os::unix::fs::MetadataExt;
  metadata.is_dir().then(|| metadata.ino() as i64)
}
#[cfg(not(unix))]
pub(crate) fn dir_identity(_metadata: &std::fs::Metadata) -> Option<i64> {
  None
}

/// Entries, their directory identities (aligned by index), and crawl stats.
pub(crate) fn crawl_cancellable(
  options: &CrawlOptions,
  check: &impl Fn() -> Result<()>,
) -> Result<(Vec<CrawledEntry>, Vec<Option<i64>>, CrawlStats)> {
  let policy = PathPolicy::new(options.config.clone());
  let mut entries = Vec::new();
  let mut idents = Vec::new();
  let mut stats = CrawlStats {
    visited: 0,
    yielded: 0,
    skipped: 0,
    errors: Vec::new(),
  };
  for root in options.config.roots.iter().filter(|r| r.enabled) {
    visit(
      &root.path,
      0,
      options,
      &policy,
      check,
      &mut entries,
      &mut idents,
      &mut stats,
    )?;
  }
  Ok((entries, idents, stats))
}
#[allow(clippy::too_many_arguments)]
fn visit(
  path: &Path,
  depth: usize,
  options: &CrawlOptions,
  policy: &PathPolicy,
  check: &impl Fn() -> Result<()>,
  entries: &mut Vec<CrawledEntry>,
  idents: &mut Vec<Option<i64>>,
  stats: &mut CrawlStats,
) -> Result<()> {
  check()?;
  stats.visited += 1;
  let decision = policy.evaluate(path, Some(&options.query));
  if !decision.allowed {
    stats.skipped += 1;
    return Ok(());
  }
  let metadata = match std::fs::symlink_metadata(path) {
    Ok(m) => m,
    Err(e) => {
      stats.errors.push(format!("{}: {e}", path.display()));
      return Ok(());
    }
  };
  check()?;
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
    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
    .and_then(|d| i64::try_from(d.as_secs()).ok());
  idents.push(dir_identity(&metadata));
  entries.push(CrawledEntry {
    path: decision.path.clone(),
    kind,
    size: metadata.is_file().then_some(metadata.len()),
    mtime,
    decision,
  });
  stats.yielded += 1;
  if metadata.is_dir() && options.max_depth.is_none_or(|max| depth < max) {
    let children = match std::fs::read_dir(path) {
      Ok(r) => r,
      Err(e) => {
        stats.errors.push(format!("{}: {e}", path.display()));
        return Ok(());
      }
    };
    check()?;
    for child in children {
      check()?;
      match child {
        Ok(child) => visit(
          &child.path(),
          depth + 1,
          options,
          policy,
          check,
          entries,
          idents,
          stats,
        )?,
        Err(e) => stats.errors.push(format!("{}: {e}", path.display())),
      }
    }
  }
  Ok(())
}
