//! Synthetic-event tests for the KU-5 engine. Filesystem fixtures live in the OS temp
//! directory; no test touches a real Kuntu home.
use super::*;
// Used only by the unix-gated cases below.
#[cfg(unix)]
use rusqlite::params;
use std::collections::{BTreeSet, VecDeque};
use std::fs;

pub(crate) type EntrySnapshot = HashMap<String, (i64, Option<i64>, Option<i64>)>;

pub(crate) fn temp_dir(name: &str) -> PathBuf {
  let nonce = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_nanos();
  std::env::temp_dir().join(format!(
    "kuntu-engine-{name}-{nonce}-{}",
    std::process::id()
  ))
}

/// Builds the tree, indexes it fully, and returns the index with its config.
pub(crate) fn fixture(
  name: &str,
  build: impl FnOnce(&Path),
) -> (PathBuf, KuntuIndex, SearchConfig) {
  let root = temp_dir(name);
  fs::create_dir_all(&root).unwrap();
  build(&root);
  let config = SearchConfig {
    roots: vec![SearchRoot::new(&root)],
  };
  // Use the normalized root: scopes must start with the stored root path.
  let root = config.roots[0].path.clone();
  let mut index = KuntuIndex::open_memory().unwrap();
  index.rebuild(&config).unwrap();
  (root, index, config)
}

/// Runs the queue until it is empty and returns the totals.
pub(crate) fn drain(index: &mut KuntuIndex) -> ReconcileStats {
  let mut total = ReconcileStats::default();
  loop {
    let step = index.reconcile_pending(10_000).unwrap();
    total.processed += step.processed;
    total.writes += step.writes;
    total.full_rebuilds += step.full_rebuilds;
    if step.remaining == 0 || step.processed == 0 {
      total.remaining = step.remaining;
      return total;
    }
  }
}

/// The snapshot a full rebuild of the same tree would store.
pub(crate) fn fresh_snapshot(config: &SearchConfig) -> EntrySnapshot {
  let mut fresh = KuntuIndex::open_memory().unwrap();
  fresh.rebuild(config).unwrap();
  fresh.snapshot().unwrap()
}

// No caller at 08ed121 either; kept as the equivalence check for future KU-5 cases.
#[allow(dead_code)]
pub(crate) fn assert_matches_full_rebuild(index: &KuntuIndex, config: &SearchConfig) {
  assert_eq!(index.snapshot().unwrap(), fresh_snapshot(config));
}

pub(crate) fn root_id_of(index: &KuntuIndex, config: &SearchConfig) -> i64 {
  index
    .find_root_id(&config.roots[0])
    .unwrap()
    .expect("root registered")
}

pub(crate) fn dir_scope(path: impl Into<PathBuf>) -> DirtyScope {
  DirtyScope::Directory(path.into())
}

struct Synthetic {
  identity: SourceIdentity,
  caps: SourceCaps,
  batches: VecDeque<ChangeBatch>,
  resume: Resume,
}

impl Synthetic {
  fn new(batches: Vec<ChangeBatch>) -> Self {
    Self {
      identity: identity("v1", Some("j1")),
      caps: SourceCaps {
        persistent_cursor: true,
        reports_names: false,
        recursive: true,
      },
      batches: batches.into(),
      resume: Resume::Continued,
    }
  }
}

impl ChangeSource for Synthetic {
  fn identity(&self) -> SourceIdentity {
    self.identity.clone()
  }
  fn capabilities(&self) -> SourceCaps {
    self.caps
  }
  fn resume(&mut self, _root: &Path, _from: Option<&StoredCursor>) -> Result<Resume> {
    Ok(self.resume.clone())
  }
  fn next_batch(&mut self, _deadline: std::time::Instant) -> Result<Option<ChangeBatch>> {
    Ok(self.batches.pop_front())
  }
}

fn identity(volume: &str, journal: Option<&str>) -> SourceIdentity {
  SourceIdentity {
    backend: "synthetic".to_string(),
    volume_id: volume.to_string(),
    journal_id: journal.map(str::to_string),
  }
}

#[test]
fn direct_children_seek_skips_subtrees_and_keeps_byte_order() {
  let (root, index, config) = fixture("seek", |root| {
    fs::create_dir_all(root.join("a")).unwrap();
    fs::write(root.join("a/child.md"), "x").unwrap();
    fs::create_dir_all(root.join("a-foo")).unwrap();
    fs::write(root.join("a-foo/x.md"), "x").unwrap();
    fs::write(root.join("a0"), "x").unwrap();
    fs::create_dir_all(root.join("b/deep")).unwrap();
    fs::write(root.join("b/deep/y.md"), "x").unwrap();
  });
  let root_key = root.to_string_lossy().into_owned();
  let children: BTreeSet<String> =
    direct_children(&index.conn.raw, root_id_of(&index, &config), &root_key)
      .unwrap()
      .into_keys()
      .collect();
  fs::remove_dir_all(&root).unwrap();

  let expected: BTreeSet<String> = ["a", "a-foo", "a0", "b"]
    .iter()
    .map(|name| root.join(name).to_string_lossy().into_owned())
    .collect();
  assert_eq!(children, expected);
}

#[test]
fn synthetic_events_match_a_full_rebuild_after_mixed_changes() {
  let (root, mut index, config) = fixture("equivalence", |root| {
    fs::create_dir_all(root.join("dir1/sub")).unwrap();
    fs::create_dir_all(root.join("dir2")).unwrap();
    fs::write(root.join("keep.md"), "keep\n").unwrap();
    fs::write(root.join("gone.md"), "gone\n").unwrap();
    fs::write(root.join("dir1/a.md"), "a\n").unwrap();
    fs::write(root.join("dir1/sub/b.md"), "b\n").unwrap();
    fs::write(root.join("dir2/c.md"), "c\n").unwrap();
  });

  fs::remove_file(root.join("gone.md")).unwrap();
  fs::write(root.join("keep.md"), "keep, now longer\n").unwrap();
  fs::write(root.join("new.md"), "new\n").unwrap();
  fs::remove_dir_all(root.join("dir1/sub")).unwrap();
  fs::create_dir_all(root.join("dir1/sub2")).unwrap();
  fs::write(root.join("dir1/sub2/d.md"), "d\n").unwrap();
  fs::rename(root.join("dir2/c.md"), root.join("moved.md")).unwrap();
  fs::create_dir_all(root.join("fresh")).unwrap();
  fs::write(root.join("fresh/e.md"), "e\n").unwrap();

  // What the events report: each changed entry's parent directory.
  index
    .enqueue_dirty(
      &config.roots[0],
      &[
        dir_scope(&root),
        dir_scope(root.join("dir1")),
        dir_scope(root.join("dir2")),
        dir_scope(root.join("fresh")),
      ],
      None,
    )
    .unwrap();
  let stats = drain(&mut index);
  let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
  fs::remove_dir_all(&root).unwrap();

  assert!(matches, "incremental result differs from a full rebuild");
  assert_eq!(stats.remaining, 0);
}

#[test]
#[cfg(unix)] // directory identity is the unix inode; Windows replaces open directories differently
fn replaced_directory_at_the_same_path_is_rescanned() {
  let (root, mut index, config) = fixture("replace", |root| {
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::write(root.join("dir/old.md"), "old\n").unwrap();
  });
  // Holding the old directory open keeps its inode, so the replacement gets a new identity.
  let held = fs::File::open(root.join("dir")).unwrap();
  fs::remove_dir_all(root.join("dir")).unwrap();
  fs::create_dir(root.join("dir")).unwrap();
  fs::write(root.join("dir/new.md"), "new\n").unwrap();

  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(&root)], None)
    .unwrap();
  drain(&mut index);
  drop(held);

  let snapshot = index.snapshot().unwrap();
  let old_present = snapshot.keys().any(|path| path.ends_with("old.md"));
  let new_present = snapshot.keys().any(|path| path.ends_with("new.md"));
  let matches = snapshot == fresh_snapshot(&config);
  fs::remove_dir_all(&root).unwrap();

  assert!(!old_present);
  assert!(new_present);
  assert!(matches);
}

#[test]
fn directory_replaced_by_a_file_drops_its_old_contents() {
  let (root, mut index, config) = fixture("type-change", |root| {
    fs::create_dir_all(root.join("thing")).unwrap();
    fs::write(root.join("thing/inner.md"), "inner\n").unwrap();
  });
  fs::remove_dir_all(root.join("thing")).unwrap();
  fs::write(root.join("thing"), "now a file\n").unwrap();

  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(&root)], None)
    .unwrap();
  drain(&mut index);
  let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
  fs::remove_dir_all(&root).unwrap();

  assert!(matches);
}

#[test]
fn vanished_directory_is_removed_through_its_parent() {
  let (root, mut index, config) = fixture("vanished", |root| {
    fs::create_dir_all(root.join("gone_dir/inner")).unwrap();
    fs::write(root.join("gone_dir/inner/x.md"), "x\n").unwrap();
  });
  fs::remove_dir_all(root.join("gone_dir")).unwrap();

  // Only the vanished directory is reported. The engine must re-list its parent.
  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(root.join("gone_dir"))], None)
    .unwrap();
  drain(&mut index);
  let leftovers = index
    .snapshot()
    .unwrap()
    .keys()
    .filter(|path| path.contains("gone_dir"))
    .count();
  let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(leftovers, 0);
  assert!(matches);
}

#[cfg(unix)]
#[test]
fn symlinked_ancestor_is_never_followed_and_marks_the_root_dirty() {
  let outside = temp_dir("outside");
  fs::create_dir_all(&outside).unwrap();
  fs::write(outside.join("secret.md"), "secret\n").unwrap();
  let (root, mut index, config) = fixture("symlink", |root| {
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
  });
  fs::write(outside.join("new-secret.md"), "more\n").unwrap();

  index
    .enqueue_dirty(
      &config.roots[0],
      &[dir_scope(root.join("link").join("inner"))],
      None,
    )
    .unwrap();
  drain(&mut index);
  let dirty = index.status().unwrap()[0].dirty;
  let leaked = index
    .snapshot()
    .unwrap()
    .keys()
    .any(|path| path.contains("secret"));
  fs::remove_dir_all(&root).unwrap();
  fs::remove_dir_all(&outside).unwrap();

  assert!(!leaked);
  assert!(dirty);
}

// APFS refuses non-UTF-8 file names, so this can only run where the filesystem allows them.
#[cfg(target_os = "linux")]
#[test]
fn non_utf8_name_blocks_deletes_in_its_directory() {
  use std::ffi::OsStr;
  use std::os::unix::ffi::OsStrExt;
  let (root, mut index, config) = fixture("non-utf8", |root| {
    fs::write(root.join("keep.md"), "keep\n").unwrap();
    fs::write(root.join("gone.md"), "gone\n").unwrap();
  });
  fs::remove_file(root.join("gone.md")).unwrap();
  fs::write(root.join(OsStr::from_bytes(b"bad\xff.md")), "bad\n").unwrap();

  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(&root)], None)
    .unwrap();
  drain(&mut index);
  let still_stored = index
    .snapshot()
    .unwrap()
    .keys()
    .any(|path| path.ends_with("gone.md"));
  let dirty = index.status().unwrap()[0].dirty;
  fs::remove_dir_all(&root).unwrap();

  // The stored path is lossy, so a delete could hit the wrong row. Keep it and mark the root.
  assert!(still_stored);
  assert!(dirty);
}

#[test]
fn overflowing_queue_collapses_to_one_root_scope_and_rebuilds() {
  let (root, mut index, config) = fixture("overflow", |root| {
    fs::write(root.join("file.md"), "x\n").unwrap();
  });
  let scopes: Vec<DirtyScope> = (0..=DIRTY_OVERFLOW_LIMIT)
    .map(|n| dir_scope(root.join(format!("d{n}"))))
    .collect();
  let enqueued = index
    .enqueue_dirty(&config.roots[0], &scopes, None)
    .unwrap();
  let pending = index.pending(&config.roots[0]).unwrap();
  let stats = drain(&mut index);
  let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
  fs::remove_dir_all(&root).unwrap();

  assert!(enqueued.collapsed_to_root);
  assert!(pending.whole_root);
  assert_eq!(pending.scopes, 1);
  assert_eq!(stats.full_rebuilds, 1);
  assert_eq!(stats.remaining, 0);
  assert!(matches);
}

#[test]
fn pending_subtree_covers_a_descendant_scope() {
  let (root, mut index, config) = fixture("cover", |root| {
    fs::create_dir_all(root.join("a/b")).unwrap();
  });
  index
    .enqueue_dirty(
      &config.roots[0],
      &[DirtyScope::Subtree(root.join("a"))],
      None,
    )
    .unwrap();
  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(root.join("a/b"))], None)
    .unwrap();
  let pending = index.pending(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(pending.scopes, 1);
  assert!(!pending.whole_root);
}

#[test]
fn reconcile_respects_its_budget_and_leaves_the_rest_queued() {
  let (root, mut index, config) = fixture("budget", |root| {
    for name in ["a", "b", "c"] {
      fs::create_dir_all(root.join(name)).unwrap();
    }
  });
  index
    .enqueue_dirty(
      &config.roots[0],
      &[
        dir_scope(root.join("a")),
        dir_scope(root.join("b")),
        dir_scope(root.join("c")),
      ],
      None,
    )
    .unwrap();
  let step = index.reconcile_pending(1).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(step.processed, 1);
  assert_eq!(step.remaining, 2);
}

#[test]
fn batch_stores_the_cursor_with_its_scopes() {
  let (root, mut index, config) = fixture("cursor", |_| {});
  let stats = index
    .ingest_batch(
      &config.roots[0],
      &identity("v1", Some("j1")),
      ChangeBatch {
        scopes: vec![dir_scope(&root)],
        cursor: Some("42".to_string()),
        lossy: None,
      },
    )
    .unwrap();
  let stored = index.stored_cursor(&config.roots[0]).unwrap();
  let pending = index.pending(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert!(!stats.collapsed_to_root);
  assert_eq!(pending.scopes, 1);
  assert_eq!(
    stored,
    Some(StoredCursor {
      identity: identity("v1", Some("j1")),
      position: Some("42".to_string()),
      generation: 0,
    })
  );
}

#[test]
fn identity_change_and_lossy_batches_collapse_to_the_root() {
  let (root, mut index, config) = fixture("trust", |_| {});
  index
    .ingest_batch(
      &config.roots[0],
      &identity("v1", Some("j1")),
      ChangeBatch {
        scopes: vec![dir_scope(&root)],
        cursor: Some("1".to_string()),
        lossy: None,
      },
    )
    .unwrap();
  drain(&mut index);

  // A different volume identity cannot resume from the stored position.
  index
    .ingest_batch(
      &config.roots[0],
      &identity("v2", Some("j9")),
      ChangeBatch {
        scopes: vec![dir_scope(&root)],
        cursor: Some("2".to_string()),
        lossy: None,
      },
    )
    .unwrap();
  let after_identity = index.pending(&config.roots[0]).unwrap();
  let stored_after_identity = index.stored_cursor(&config.roots[0]).unwrap().unwrap();
  drain(&mut index);

  // A lossy batch says events may be missing. The position must not be kept.
  index
    .ingest_batch(
      &config.roots[0],
      &identity("v2", Some("j9")),
      ChangeBatch {
        scopes: vec![dir_scope(&root)],
        cursor: Some("9".to_string()),
        lossy: Some("kernel dropped events".to_string()),
      },
    )
    .unwrap();
  let after_lossy = index.pending(&config.roots[0]).unwrap();
  let stored_after_lossy = index.stored_cursor(&config.roots[0]).unwrap().unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert!(after_identity.whole_root);
  assert_eq!(stored_after_identity.position, None);
  assert!(after_lossy.whole_root);
  assert_eq!(after_lossy.scopes, 1);
  assert_eq!(stored_after_lossy.position, None);
}

#[test]
fn resume_without_a_stored_position_queues_a_root_rebuild() {
  let (root, mut index, config) = fixture("resume", |_| {});
  let mut source = Synthetic::new(vec![]);

  let verdict = index.resume_source(&config.roots[0], &mut source).unwrap();
  let pending = index.pending(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert!(matches!(verdict, Resume::Gap(_)));
  assert!(pending.whole_root);
}

#[test]
fn resume_continues_from_a_stored_position_without_queuing() {
  let (root, mut index, config) = fixture("resume-ok", |_| {});
  index
    .ingest_batch(
      &config.roots[0],
      &identity("v1", Some("j1")),
      ChangeBatch {
        scopes: vec![],
        cursor: Some("7".to_string()),
        lossy: None,
      },
    )
    .unwrap();
  let mut source = Synthetic::new(vec![]);

  let verdict = index.resume_source(&config.roots[0], &mut source).unwrap();
  let pending = index.pending(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(verdict, Resume::Continued);
  assert_eq!(pending.scopes, 0);
}

#[test]
fn pump_stores_every_ready_batch() {
  let (root, mut index, config) = fixture("pump", |root| {
    fs::create_dir_all(root.join("p")).unwrap();
  });
  let mut source = Synthetic::new(vec![
    ChangeBatch {
      scopes: vec![dir_scope(root.join("p"))],
      cursor: Some("1".to_string()),
      lossy: None,
    },
    ChangeBatch {
      scopes: vec![dir_scope(root.join("p"))],
      cursor: Some("2".to_string()),
      lossy: None,
    },
  ]);
  let batches = index.pump_source(&config.roots[0], &mut source).unwrap();
  let stored = index.stored_cursor(&config.roots[0]).unwrap().unwrap();
  let pending = index.pending(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(batches, 2);
  assert_eq!(stored.position, Some("2".to_string()));
  assert_eq!(pending.scopes, 1);
}

#[test]
#[cfg(unix)] // needs a shared store, which only unix can open
fn minor_one_store_gains_the_directory_identity_column_on_open() {
  // Stores need a real (non-symlinked) directory, so use the scratch dir the store tests use.
  let scratch = PathBuf::from(
    std::env::var_os("KUNTU_TEST_DIR").expect("KUNTU_TEST_DIR under scratch required"),
  );
  let base = scratch.join(format!("migrate-{}", std::process::id()));
  let _ = fs::remove_dir_all(&base);
  fs::create_dir_all(&base).unwrap();
  let root = base.join("root");
  fs::create_dir_all(root.join("d")).unwrap();
  fs::write(root.join("d/file.md"), "x\n").unwrap();
  let config = SearchConfig {
    roots: vec![SearchRoot::new(&root)],
  };
  let home = Home::open(&base.join("home")).unwrap();
  {
    let mut writer = KuntuIndex::open_shared(home.clone(), false, "strict").unwrap();
    writer.register_root(&config.roots[0]).unwrap();
    assert!(writer.acquire_writer().unwrap());
    writer.rebuild(&config).unwrap();
    // Simulate a store written before minor 2: no identity column, minor 1 in meta.
    writer
      .conn
      .raw
      .execute_batch("ALTER TABLE entries DROP COLUMN dir_ident;")
      .unwrap();
    writer
      .conn
      .raw
      .execute(
        "UPDATE meta SET value=1 WHERE key IN ('schema_minor','min_writer_minor')",
        [],
      )
      .unwrap();
  }

  // Migration runs when a writer takes the lease, as minor 1 does.
  let mut reopened = KuntuIndex::open_shared(home, false, "strict").unwrap();
  assert!(reopened.acquire_writer().unwrap());
  let minor: i64 = reopened
    .conn
    .raw
    .query_row("SELECT value FROM meta WHERE key='schema_minor'", [], |r| {
      r.get(0)
    })
    .unwrap();
  let column_readable = reopened
    .conn
    .raw
    .query_row("SELECT dir_ident FROM entries LIMIT 1", [], |r| {
      r.get::<_, Option<i64>>(0)
    })
    .is_ok();
  drop(reopened);
  fs::remove_dir_all(&base).unwrap();

  assert_eq!(minor, 2);
  assert!(column_readable);
}

#[test]
#[cfg(unix)] // directory identity is the unix inode; Windows replaces open directories differently
fn only_directories_carry_an_identity_after_a_full_build() {
  let (root, index, config) = fixture("identity", |root| {
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::write(root.join("dir/file.md"), "x\n").unwrap();
  });
  let rows: Vec<(String, i64, Option<i64>)> = index
    .conn
    .raw
    .prepare("SELECT path,kind,dir_ident FROM entries WHERE root_id=?1")
    .unwrap()
    .query_map(params![root_id_of(&index, &config)], |r| {
      Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap();
  fs::remove_dir_all(&root).unwrap();

  for (path, kind, ident) in rows {
    if kind == 2 {
      assert!(ident.is_some(), "directory {path} has no identity");
    } else {
      assert!(ident.is_none(), "non-directory {path} stores an identity");
    }
  }
}

#[test]
fn an_unchanged_directory_rescan_writes_nothing() {
  let (root, mut index, config) = fixture("noop-scope", |root| {
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::write(root.join("a/b/c.md"), "c\n").unwrap();
  });
  index
    .enqueue_dirty(
      &config.roots[0],
      &[DirtyScope::Subtree(root.join("a"))],
      None,
    )
    .unwrap();
  let step = index.reconcile_pending(10).unwrap();
  fs::remove_dir_all(&root).unwrap();

  // The subtree scope re-checks itself and its one child directory.
  assert_eq!(step.processed, 2);
  assert_eq!(step.writes, 0);
  assert_eq!(step.remaining, 0);
}

#[test]
#[cfg(unix)] // directory identity is the unix inode; Windows replaces open directories differently
fn replaced_root_directory_forces_a_root_rebuild() {
  let (root, mut index, config) = fixture("root-replaced", |root| {
    fs::write(root.join("old.md"), "old\n").unwrap();
  });
  // Keep the old root open and renamed away, so the new root cannot reuse its inode.
  let held = fs::File::open(&root).unwrap();
  let moved = PathBuf::from(format!("{}-moved", root.display()));
  fs::rename(&root, &moved).unwrap();
  fs::create_dir(&root).unwrap();
  fs::write(root.join("new.md"), "new\n").unwrap();

  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(&root)], None)
    .unwrap();
  let stats = drain(&mut index);
  let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
  drop(held);
  fs::remove_dir_all(&root).unwrap();
  fs::remove_dir_all(&moved).unwrap();

  assert_eq!(stats.full_rebuilds, 1);
  assert!(matches);
}

#[test]
fn policy_revision_change_forces_a_root_rebuild() {
  let (root, mut index, config) = fixture("policy-revision", |root| {
    fs::write(root.join("a.md"), "a\n").unwrap();
  });
  index
    .conn
    .raw
    .execute(
      "UPDATE root_state SET policy_revision=policy_revision+1",
      [],
    )
    .unwrap();
  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(&root)], None)
    .unwrap();
  let stats = drain(&mut index);
  let (policy, scanned): (i64, i64) = index
    .conn
    .raw
    .query_row(
      "SELECT policy_revision,scan_policy_revision FROM root_state",
      [],
      |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(stats.full_rebuilds, 1);
  assert_eq!(policy, scanned);
}

#[test]
fn incremental_passes_keep_the_root_ready() {
  let (root, mut index, config) = fixture("ready", |root| {
    fs::create_dir_all(root.join("sub")).unwrap();
  });
  fs::write(root.join("sub/new.md"), "new\n").unwrap();
  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(root.join("sub"))], None)
    .unwrap();
  drain(&mut index);
  let status: String = index
    .conn
    .raw
    .query_row("SELECT status FROM root_state", [], |r| r.get(0))
    .unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(status, "ready");
}

#[test]
#[cfg(unix)] // needs a shared store, which only unix can open
fn non_writer_handoff_is_applied_by_the_writer() {
  // Stores need a real (non-symlinked) directory, so use the scratch dir the store tests use.
  let scratch = PathBuf::from(
    std::env::var_os("KUNTU_TEST_DIR").expect("KUNTU_TEST_DIR under scratch required"),
  );
  let base = scratch.join(format!("handoff-{}", std::process::id()));
  let _ = fs::remove_dir_all(&base);
  let root = base.join("root");
  fs::create_dir_all(root.join("x")).unwrap();
  let config = SearchConfig {
    roots: vec![SearchRoot::new(&root)],
  };
  let home = Home::open(&base.join("home")).unwrap();
  let mut writer = KuntuIndex::open_shared(home.clone(), false, "strict").unwrap();
  writer.register_root(&config.roots[0]).unwrap();
  assert!(writer.acquire_writer().unwrap());
  writer.rebuild(&config).unwrap();

  // A second process without the lease hands over its scope.
  let mut client = KuntuIndex::open_shared(home, false, "strict").unwrap();
  let id = client
    .submit_dirty(&config.roots[0], &[dir_scope(root.join("x"))])
    .unwrap();
  let before = writer.pending(&config.roots[0]).unwrap();
  writer.drain_requests().unwrap();
  let state: String = writer
    .conn
    .raw
    .query_row("SELECT state FROM requests WHERE id=?1", params![id], |r| {
      r.get(0)
    })
    .unwrap();
  let after = writer.pending(&config.roots[0]).unwrap();
  drop(client);
  drop(writer);
  fs::remove_dir_all(&base).unwrap();

  assert_eq!(before.scopes, 0);
  assert_eq!(state, "done");
  assert_eq!(after.scopes, 1);
}

#[test]
fn batch_from_an_older_generation_queues_but_keeps_the_position() {
  let (root, mut index, config) = fixture("generation", |root| {
    fs::create_dir_all(root.join("g")).unwrap();
  });
  let current = index.current_generation(&config.roots[0]).unwrap();
  index
    .ingest_batch_in_generation(
      &config.roots[0],
      &identity("v1", Some("j1")),
      current,
      ChangeBatch {
        scopes: vec![],
        cursor: Some("10".to_string()),
        lossy: None,
      },
    )
    .unwrap();
  // A batch from an epoch that has since been replaced arrives late.
  index
    .ingest_batch_in_generation(
      &config.roots[0],
      &identity("v1", Some("j1")),
      current - 1,
      ChangeBatch {
        scopes: vec![dir_scope(root.join("g"))],
        cursor: Some("99".to_string()),
        lossy: None,
      },
    )
    .unwrap();
  let stored = index.stored_cursor(&config.roots[0]).unwrap().unwrap();
  let pending = index.pending(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(stored.position, Some("10".to_string()));
  assert_eq!(stored.generation, current);
  assert_eq!(pending.scopes, 1);
}

#[test]
fn gap_starts_a_new_generation() {
  let (root, mut index, config) = fixture("gap-generation", |_| {});
  let before = index.current_generation(&config.roots[0]).unwrap();
  let mut source = Synthetic::new(vec![]);
  index.resume_source(&config.roots[0], &mut source).unwrap();
  let after = index.current_generation(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(after, before + 1);
}

#[cfg(unix)]
#[test]
fn unreadable_directory_keeps_its_rows_and_is_repaired_when_readable_again() {
  use std::os::unix::fs::PermissionsExt;
  let (root, mut index, config) = fixture("hole", |root| {
    fs::create_dir_all(root.join("locked")).unwrap();
    fs::write(root.join("locked/kept.md"), "kept\n").unwrap();
  });
  fs::write(root.join("locked/added.md"), "added\n").unwrap();
  fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(root.join("locked"))], None)
    .unwrap();
  let step = index.reconcile_pending(10).unwrap();
  let kept_while_unreadable = index
    .snapshot()
    .unwrap()
    .keys()
    .any(|path| path.ends_with("kept.md"));
  let blocked = index.freshness(&config.roots[0]).unwrap();

  fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
  let retried = index.retry_holes().unwrap();
  drain(&mut index);
  let repaired = index.freshness(&config.roots[0]).unwrap();
  let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
  fs::remove_dir_all(&root).unwrap();

  assert_eq!(step.holes, 1);
  assert!(kept_while_unreadable, "unreadable directory lost its rows");
  assert!(!blocked.caught_up);
  assert!(blocked.reasons.iter().any(|r| r.contains("coverage hole")));
  assert!(blocked
    .reasons
    .iter()
    .any(|r| r.contains("permission denied")));
  assert_eq!(retried, 1);
  assert!(
    repaired.caught_up,
    "reasons after repair: {:?}",
    repaired.reasons
  );
  assert!(matches);
}

#[test]
fn freshness_is_caught_up_when_nothing_is_queued() {
  let (root, mut index, config) = fixture("fresh", |root| {
    fs::create_dir_all(root.join("a")).unwrap();
  });
  let idle = index.freshness(&config.roots[0]).unwrap();
  index
    .enqueue_dirty(&config.roots[0], &[dir_scope(root.join("a"))], None)
    .unwrap();
  let queued = index.freshness(&config.roots[0]).unwrap();
  drain(&mut index);
  let drained = index.freshness(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert!(idle.caught_up);
  assert!(!queued.caught_up);
  assert!(drained.caught_up);
}

#[test]
fn pre_minor_two_private_store_gains_the_identity_column_on_open() {
  let dir = temp_dir("private-migrate");
  fs::create_dir_all(&dir).unwrap();
  let db = dir.join("index.db");
  let root = dir.join("root");
  fs::create_dir_all(root.join("a")).unwrap();
  fs::write(root.join("a/f.md"), "x\n").unwrap();
  let config = SearchConfig {
    roots: vec![SearchRoot::new(&root)],
  };
  let root = config.roots[0].path.clone();
  {
    let mut index = KuntuIndex::open(&db).unwrap();
    index.rebuild(&config).unwrap();
    // The shape of a pre-v0.6.1 private store: no identity column, minor 1 in meta.
    index
      .conn
      .raw
      .execute_batch("ALTER TABLE entries DROP COLUMN dir_ident;")
      .unwrap();
    index
      .conn
      .raw
      .execute(
        "UPDATE meta SET value=1 WHERE key IN ('schema_minor','min_writer_minor')",
        [],
      )
      .unwrap();
  }

  let mut reopened = KuntuIndex::open(&db).unwrap();
  // The writer lease (and with it the minor migration) is taken on the first write.
  fs::write(root.join("a/new.md"), "n\n").unwrap();
  reopened
    .enqueue_dirty(&config.roots[0], &[dir_scope(root.join("a"))], None)
    .unwrap();
  drain(&mut reopened);
  let column_readable = reopened
    .conn
    .raw
    .query_row("SELECT dir_ident FROM entries LIMIT 1", [], |r| {
      r.get::<_, Option<i64>>(0)
    })
    .is_ok();
  let matches = reopened.snapshot().unwrap() == fresh_snapshot(&config);
  drop(reopened);
  fs::remove_dir_all(&dir).unwrap();

  assert!(column_readable);
  assert!(matches);
}

/// A scope that leaves the root, or that could (any `..`), is refused before it is queued.
#[test]
fn scopes_that_leave_the_root_are_refused_and_nothing_outside_is_indexed() {
  let outside = temp_dir("escape-target");
  fs::create_dir_all(&outside).unwrap();
  let (root, mut index, config) = fixture("escape", |root| {
    fs::create_dir_all(root.join("a")).unwrap();
  });
  fs::write(outside.join("outside-note.md"), "note\n").unwrap();
  let name = outside.file_name().unwrap();
  let mut sibling = root.clone().into_os_string();
  sibling.push("-sibling");
  let bad = [
    root.join("..").join(name),
    root.join("a/../..").join(name),
    root.join("./a/../..").join(name),
    root.join(".."),
    root.join("a/.."),
    PathBuf::from("./a/../../x"),
    PathBuf::from("../x"),
    PathBuf::from("a"),
    PathBuf::new(),
    outside.clone(),
    root.parent().unwrap().to_path_buf(),
    PathBuf::from(sibling),
  ];

  let mut accepted = Vec::new();
  let mut leaked = BTreeSet::new();
  for path in &bad {
    for scope in [dir_scope(path), DirtyScope::Subtree(path.clone())] {
      let refused = matches!(
        index.enqueue_dirty(&config.roots[0], std::slice::from_ref(&scope), None),
        Err(IndexError::Io(ref error)) if error.kind() == std::io::ErrorKind::InvalidInput
      );
      if !refused || index.pending(&config.roots[0]).unwrap().scopes != 0 {
        accepted.push(scope);
      }
      drain(&mut index);
      // Checked per scope: a later full rebuild would erase the evidence.
      leaked.extend(
        index
          .snapshot()
          .unwrap()
          .into_keys()
          .filter(|path| path.contains("outside-note")),
      );
    }
  }
  fs::remove_dir_all(&root).unwrap();
  fs::remove_dir_all(&outside).unwrap();

  assert!(leaked.is_empty(), "indexed outside the root: {leaked:?}");
  assert!(accepted.is_empty(), "not refused: {accepted:#?}");
}

#[test]
fn one_bad_scope_refuses_the_whole_batch_and_keeps_the_position() {
  let (root, mut index, config) = fixture("escape-batch", |_| {});
  let result = index.ingest_batch(
    &config.roots[0],
    &identity("v1", Some("j1")),
    ChangeBatch {
      scopes: vec![dir_scope(&root), dir_scope(root.join("../x"))],
      cursor: Some("5".to_string()),
      lossy: None,
    },
  );
  let pending = index.pending(&config.roots[0]).unwrap();
  let stored = index.stored_cursor(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert!(result.is_err());
  assert_eq!(pending.scopes, 0);
  assert_eq!(stored, None);
}

#[test]
fn handoff_and_writer_refuse_a_scope_that_leaves_the_root() {
  let (root, mut index, config) = fixture("escape-handoff", |_| {});
  let scopes = [dir_scope(root.join("../x"))];

  let submitted = index.submit_dirty(&config.roots[0], &scopes);
  let requests: i64 = index
    .conn
    .raw
    .query_row("SELECT count(*) FROM requests", [], |r| r.get(0))
    .unwrap();
  // A request written by an older client still reaches the writer.
  let payload = dirty_payload_encode(&config.roots[0], &scopes);
  let applied = index.apply_dirty_request(&config.roots[0], &payload);
  let pending = index.pending(&config.roots[0]).unwrap();
  fs::remove_dir_all(&root).unwrap();

  assert!(submitted.is_err());
  assert_eq!(requests, 0);
  assert!(applied.is_err());
  assert_eq!(pending.scopes, 0);
}

/// A queue persisted before the check existed must not be able to read outside either.
#[test]
fn escaping_row_already_in_the_queue_is_not_read() {
  let outside = temp_dir("queued-target");
  fs::create_dir_all(&outside).unwrap();
  let (root, mut index, config) = fixture("escape-queued", |_| {});
  fs::write(outside.join("outside-note.md"), "note\n").unwrap();
  let escaping = root.join("..").join(outside.file_name().unwrap());
  index
    .conn
    .raw
    .execute(
      "INSERT INTO dirty_paths(root_id,path,reason,queued_at) VALUES(?1,?2,'D',1)",
      rusqlite::params![root_id_of(&index, &config), escaping.to_string_lossy()],
    )
    .unwrap();

  let stats = drain(&mut index);
  let leaked = index
    .snapshot()
    .unwrap()
    .keys()
    .any(|path| path.contains("outside-note"));
  fs::remove_dir_all(&root).unwrap();
  fs::remove_dir_all(&outside).unwrap();

  assert!(!leaked);
  assert_eq!(stats.remaining, 0);
  assert_eq!(stats.full_rebuilds, 1);
}

#[test]
fn sub_path_spelled_with_dots_and_slashes_still_refreshes() {
  let (root, mut index, config) = fixture("spelling", |root| {
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("..c")).unwrap();
  });
  fs::write(root.join("a/b/new.md"), "new\n").unwrap();
  fs::write(root.join("..c/new.md"), "new\n").unwrap();
  let mut spelled = root.clone().into_os_string();
  spelled.push("/./a/./b/");

  let stats = index
    .enqueue_dirty(
      &config.roots[0],
      &[dir_scope(spelled), dir_scope(root.join("..c"))],
      None,
    )
    .unwrap();
  let done = drain(&mut index);
  let matches = index.snapshot().unwrap() == fresh_snapshot(&config);
  fs::remove_dir_all(&root).unwrap();

  assert!(!stats.collapsed_to_root);
  assert_eq!(done.full_rebuilds, 0);
  assert!(matches, "incremental result differs from a full rebuild");
}

#[test]
#[cfg(unix)]
fn link_that_points_outside_is_not_followed_when_it_is_the_scope() {
  let outside = temp_dir("link-target");
  fs::create_dir_all(&outside).unwrap();
  let (root, mut index, config) = fixture("link-scope", |root| {
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
  });
  fs::write(outside.join("outside-note.md"), "note\n").unwrap();

  index
    .enqueue_dirty(
      &config.roots[0],
      &[
        DirtyScope::Subtree(root.join("link")),
        DirtyScope::Subtree(root.clone()),
      ],
      None,
    )
    .unwrap();
  drain(&mut index);
  let leaked = index
    .snapshot()
    .unwrap()
    .keys()
    .any(|path| path.contains("outside-note"));
  fs::remove_dir_all(&root).unwrap();
  fs::remove_dir_all(&outside).unwrap();

  assert!(!leaked);
}
