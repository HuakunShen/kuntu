//! Path-based private store for platforms without descriptor pinning.
//!
//! Differences from `unix` that matter for review:
//! - Directories are not pinned, so a path swapped after `Home::open` is not detected.
//! - Owner and mode bits are not checked (Windows ACLs are not validated here).
//! - Symbolic links are refused at the leaf and each path component, using `symlink_metadata`.
//! - `sync_directory` is a no-op: Windows cannot fsync a directory handle.
//! Shared stores are refused by kuntu-index on this platform, so none of this reaches them.
use fs4::fs_std::FileExt;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreMode {
  Private,
  Shared,
}
pub const EPOCH: u32 = 3;
pub type Result<T> = std::io::Result<T>;
fn err(s: impl std::fmt::Display) -> std::io::Error {
  std::io::Error::other(s.to_string())
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Identity {
  format: u32,
  store_id: String,
  created_by: String,
}
pub fn resolve() -> Result<PathBuf> {
  if let Some(p) = std::env::var_os("KUNTU_HOME") {
    if p.is_empty() {
      return Err(err("Empty KUNTU_HOME."));
    }
    return Ok(p.into());
  }
  let home = std::env::var_os("USERPROFILE")
    .or_else(|| std::env::var_os("HOME"))
    .ok_or_else(|| err("HOME is absent."))?;
  Ok(PathBuf::from(home).join(".kuntu"))
}
pub fn allowed_fs(name: &str) -> bool {
  matches!(name, "apfs" | "hfs")
}
/// Same-process initialization is serialized as well as cross-process lock.
pub fn bootstrap_process_guard() -> Result<std::sync::MutexGuard<'static, ()>> {
  static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
  GUARD.lock().map_err(|_| err("Bootstrap mutex poisoned."))
}
fn fault(point: &str) {
  if std::env::var("KUNTU_FAULT").ok().as_deref() == Some(point) {
    if let Ok(p) = std::env::var("KUNTU_FAULT_MARKER") {
      std::fs::write(p, point).expect("fault handshake");
    }
    loop {
      std::thread::sleep(std::time::Duration::from_millis(10));
    }
  }
}
fn namespace_event(event: &str) {
  let _ = event;
}
fn check_leaf(name: &str) -> Result<()> {
  if name.is_empty()
    || name.contains(['/', '\\', ':'])
    || name.contains("..")
  {
    return Err(err("Invalid leaf."));
  }
  Ok(())
}
fn refuse_link(path: &Path) -> Result<()> {
  match std::fs::symlink_metadata(path) {
    Ok(m) if m.file_type().is_symlink() => Err(err("Symbolic link refused.")),
    _ => Ok(()),
  }
}

#[derive(Clone, Debug)]
pub struct Home {
  pub path: PathBuf,
}

impl Home {
  pub fn open(path: &Path) -> Result<Self> {
    let _local = bootstrap_process_guard()?;
    if !path.is_absolute() {
      return Err(err("Store home must be absolute."));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
      return Err(err("Parent traversal refused."));
    }
    let mut current = PathBuf::new();
    for c in path.components() {
      current.push(c);
      if matches!(c, Component::Normal(_)) {
        refuse_link(&current)?;
      }
    }
    std::fs::create_dir_all(path)?;
    let home = Self { path: path.into() };
    for n in ["locks", "run", "logs"] {
      std::fs::create_dir_all(home.path.join(n))?;
    }
    let _bootstrap = home
      .lock("bootstrap.lock", true)?
      .ok_or_else(|| err("Bootstrap lock unavailable."))?;
    if match home.read_file("store.json") {
      Ok(_) => false,
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
      Err(e) => return Err(e),
    } {
      let mut random = [0u8; 16];
      getrandom::fill(&mut random).map_err(err)?;
      let identity = Identity {
        format: 1,
        store_id: random.iter().map(|b| format!("{b:02x}")).collect(),
        created_by: "kuntu 0.6".into(),
      };
      let mut temp = home.file("store.json.tmp", true)?;
      temp.set_len(0)?;
      serde_json::to_writer(&mut temp, &identity).map_err(err)?;
      temp.sync_all()?;
      fault("identity_synced");
      home.rename("store.json.tmp", "store.json")?;
    }
    let _: Identity = serde_json::from_reader(home.read_file("store.json")?).map_err(err)?;
    Ok(home)
  }
  pub fn id(&self) -> Result<String> {
    let i: Identity = serde_json::from_reader(self.read_file("store.json")?).map_err(err)?;
    if i.format != 1 {
      return Err(err("Store format too new."));
    }
    Ok(i.store_id)
  }
  pub fn read_file(&self, name: &str) -> Result<File> {
    check_leaf(name)?;
    let p = self.path.join(name);
    refuse_link(&p)?;
    let f = File::open(&p)?;
    if !f.metadata()?.is_file() {
      return Err(err("Not a regular file."));
    }
    Ok(f)
  }
  pub fn file(&self, name: &str, create: bool) -> Result<File> {
    check_leaf(name)?;
    let p = self.path.join(name);
    refuse_link(&p)?;
    let f = OpenOptions::new()
      .read(true)
      .write(true)
      .create(create)
      .open(&p)?;
    if !f.metadata()?.is_file() {
      return Err(err("Untrusted file."));
    }
    Ok(f)
  }
  /// Create a new inode. Existing files are never truncated.
  pub fn create_new_file(&self, name: &str) -> Result<File> {
    check_leaf(name)?;
    OpenOptions::new()
      .read(true)
      .write(true)
      .create_new(true)
      .open(self.path.join(name))
  }
  pub fn exists(&self, name: &str) -> Result<bool> {
    match self.read_file(name) {
      Ok(_) => Ok(true),
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
      Err(e) => Err(e),
    }
  }
  /// SQLite shared-cache names need descriptor pinning, so they are unavailable here.
  pub fn sqlite_name(&self, name: &str) -> Result<String> {
    check_leaf(name)?;
    Err(err(
      "Descriptor-pinned SQLite names are unsupported on this platform.",
    ))
  }
  pub fn lock(&self, name: &str, wait: bool) -> Result<Option<Lease>> {
    check_leaf(name).map_err(|_| err("Invalid lock leaf."))?;
    let p = self.path.join("locks").join(name);
    refuse_link(&p)?;
    let mut fd = OpenOptions::new()
      .read(true)
      .write(true)
      .create(true)
      .truncate(false)
      .open(&p)?;
    if wait {
      fd.lock_exclusive()?;
    } else if !fd.try_lock_exclusive()? {
      return Ok(None);
    }
    if name == "indexer.lock" {
      fd.set_len(0)?;
      serde_json::to_writer(&mut fd,&serde_json::json!({"pid":std::process::id(),"started_at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| err(format!("lock-file: {e}")))?.as_secs(),"version":"0.6.0","exe":std::env::current_exe()?.to_string_lossy(),"schema_minor":1})).map_err(|e| err(format!("lock-file: {e}")))?;
      fd.sync_data()?;
    }
    Ok(Some(Lease {
      file: fd,
      name: name.into(),
      home: self.clone(),
    }))
  }
  pub fn lifetime(&self, epoch: u32) -> Result<ReaderGuard> {
    let lock = format!("epoch-{epoch}.lock");
    let p = self.path.join("locks").join(&lock);
    refuse_link(&p)?;
    let f = OpenOptions::new()
      .read(true)
      .write(true)
      .create(true)
      .truncate(false)
      .open(&p)?;
    f.lock_shared()?;
    if epoch < EPOCH && self.exists(&format!("gc-{epoch}.json"))? {
      FileExt::unlock(&f)?;
      let guard = self
        .lock(&format!("epoch-{epoch}.lock"), true)?
        .ok_or_else(|| err("Missing epoch capability."))?;
      if self.exists(&format!("gc-{epoch}.json"))? {
        self.resume_gc(epoch, &guard)?;
      }
      drop(guard);
      return self.lifetime(epoch);
    }
    let mut registration = self.file(&format!("lifetime-{epoch}"), true)?;
    registration.write_all(b"1")?;
    registration.sync_data()?;
    match self.remove(&format!("unused-{epoch}")) {
      Ok(()) => {}
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
      Err(e) => return Err(e),
    }
    Ok(ReaderGuard {
      file: f,
      home: self.clone(),
      epoch,
    })
  }
  pub fn rename(&self, a: &str, b: &str) -> Result<()> {
    check_leaf(a)?;
    check_leaf(b).map_err(|_| err("Invalid rename."))?;
    std::fs::rename(self.path.join(a), self.path.join(b))
      .map_err(|e| err(format!("rename-file: {e}")))
  }
  pub fn remove(&self, n: &str) -> Result<()> {
    check_leaf(n)?;
    std::fs::remove_file(self.path.join(n))
  }
  /// Windows cannot fsync a directory handle; renames rely on NTFS journaling.
  pub fn sync_directory(&self) -> Result<()> {
    Ok(())
  }
  pub fn quarantine(&self, epoch: u32) -> Result<()> {
    if epoch != EPOCH {
      return Err(err("Only the current epoch can be quarantined."));
    }
    let _lease = self
      .lock("indexer.lock", false)?
      .ok_or_else(|| err("Live writer."))?;
    let _epoch = self
      .lock(&format!("epoch-{epoch}.lock"), false)?
      .ok_or_else(|| err("Live reader."))?;
    self.resume_quarantine(epoch, &_lease, &_epoch)
  }
  pub fn resume_quarantine(&self, epoch: u32, writer: &Lease, lifetime: &Lease) -> Result<()> {
    if epoch != EPOCH
      || !writer.belongs_to(self)
      || !lifetime.belongs_to(self)
      || writer.name != "indexer.lock"
      || lifetime.name != format!("epoch-{epoch}.lock")
    {
      return Err(err(
        "Quarantine requires owned writer and epoch capabilities.",
      ));
    }
    let marker = format!("quarantine-{epoch}.json");
    let suffix = self.operation_marker(&marker)?;
    for (ext, point) in [
      ("", "quarantine_main_moved"),
      ("-wal", "quarantine_wal_moved"),
      ("-shm", "quarantine_shm_moved"),
    ] {
      let src = format!("index.v{epoch}.db{ext}");
      match self.file(&src, false) {
        Ok(_) => self.rename(&src, &format!("quarantine-{suffix}{ext}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
      }
      self.sync_directory()?;
      namespace_event(point);
      fault(point);
      fault("quarantine_renamed");
    }
    self.finish_operation(&marker)?;
    Ok(())
  }
  /// Atomic marker publication is durable before the first member operation.
  fn operation_marker(&self, marker: &str) -> Result<String> {
    if !self.exists(marker)? {
      let temporary = format!("{marker}.tmp");
      let mut random = [0; 16];
      getrandom::fill(&mut random).map_err(err)?;
      let suffix = random
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
      let mut f = self.file(&temporary, true)?;
      f.set_len(0)?;
      f.write_all(suffix.as_bytes())?;
      f.sync_all()?;
      namespace_event("marker_file_synced");
      self.rename(&temporary, marker)?;
      self.sync_directory()?;
      namespace_event("marker_directory_synced");
      fault("namespace_marker_published");
    }
    let mut suffix = String::new();
    self.read_file(marker)?.read_to_string(&mut suffix)?;
    if suffix.len() != 32 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
      return Err(err("Invalid durable operation marker."));
    }
    Ok(suffix)
  }
  fn finish_operation(&self, marker: &str) -> Result<()> {
    self.sync_directory()?;
    namespace_event("members_directory_synced");
    self.remove(marker)?;
    self.sync_directory()?;
    namespace_event("marker_removal_synced");
    Ok(())
  }
  fn resume_gc(&self, epoch: u32, guard: &Lease) -> Result<()> {
    if epoch >= EPOCH || guard.name != format!("epoch-{epoch}.lock") || !guard.belongs_to(self) {
      return Err(err("GC requires an older epoch capability."));
    }
    let marker = format!("gc-{epoch}.json");
    self.operation_marker(&marker)?;
    for (ext, point) in [
      ("", "gc_main_removed"),
      ("-wal", "gc_wal_removed"),
      ("-shm", "gc_shm_removed"),
    ] {
      match self.remove(&format!("index.v{epoch}.db{ext}")) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
      }
      self.sync_directory()?;
      namespace_event(point);
      fault(point);
    }
    match self.remove(&format!("unused-{epoch}")) {
      Ok(()) => {}
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
      Err(e) => return Err(e),
    }
    self.finish_operation(&marker)
  }
  pub fn gc_epoch(&self, epoch: u32, now: u64) -> Result<bool> {
    if epoch >= EPOCH {
      return Ok(false);
    }
    // Private legacy epochs never joined the shared lifetime protocol.
    // Their non-use cannot be established; preserve them fail-closed.
    match self.read_file(&format!("lifetime-{epoch}")) {
      Ok(mut f) => {
        let mut v = String::new();
        f.read_to_string(&mut v)?;
        if v != "1" {
          return Err(err("Unknown epoch lifetime protocol."));
        }
      }
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
      Err(e) => return Err(e),
    }
    let Some(_g) = self.lock(&format!("epoch-{epoch}.lock"), false)? else {
      return Ok(false);
    };
    if self.exists(&format!("gc-{epoch}.json"))? {
      self.resume_gc(epoch, &_g)?;
      return Ok(true);
    }
    let stamp = format!("unused-{epoch}");
    let mut f = self.file(&stamp, true)?;
    let mut s = String::new();
    f.read_to_string(&mut s)?;
    let t = s.parse::<u64>().ok();
    if t.is_none() {
      write!(f, "{now}")?;
      f.sync_all()?;
      return Ok(false);
    }
    if now.saturating_sub(t.unwrap()) < 30 * 86400 {
      return Ok(false);
    }
    self.resume_gc(epoch, &_g)?;
    Ok(true)
  }
}

#[derive(Debug)]
pub struct Lease {
  file: File,
  name: String,
  home: Home,
}
impl Lease {
  pub fn belongs_to(&self, home: &Home) -> bool {
    self.home.path == home.path
  }
}
impl Drop for Lease {
  fn drop(&mut self) {
    let _ = FileExt::unlock(&self.file);
  }
}

#[derive(Debug)]
pub struct ReaderGuard {
  file: File,
  home: Home,
  epoch: u32,
}
impl Drop for ReaderGuard {
  fn drop(&mut self) {
    let _ = self.home.remove(&format!("unused-{}", self.epoch));
    let _ = FileExt::unlock(&self.file);
  }
}

/// Read-only source directory; opening it never creates layout or identity files.
pub struct SourceDir {
  path: PathBuf,
}
impl SourceDir {
  pub fn open(path: &Path) -> Result<Self> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
      return Err(err("Invalid source directory."));
    }
    let mut current = PathBuf::new();
    for c in path.components() {
      current.push(c);
      if matches!(c, Component::Normal(_)) {
        refuse_link(&current)?;
      }
    }
    if !path.is_dir() {
      return Err(err("Invalid source directory."));
    }
    Ok(Self { path: path.into() })
  }
  pub fn read_file(&self, name: &str) -> Result<File> {
    check_leaf(name).map_err(|_| err("Invalid source leaf."))?;
    let p = self.path.join(name);
    refuse_link(&p)?;
    let f = File::open(&p)?;
    if !f.metadata()?.is_file() {
      return Err(err("Source is not a regular file."));
    }
    Ok(f)
  }
}
