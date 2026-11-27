# Changelog

## v0.6.0 release candidate

- Converges the public Space Lens scanner changes, the Xross scanner and iCloud
  work, and the M1/M2 file search engine in one Kuntu revision.
- Adds cooperative cancellation, deadlines, progress and bounded scan admission
  to the generic tree scanner. Opt-in symlink following works in ordinary and
  collapsed traversal. Existing callers keep the no-follow default.
- Integrates public PR #12's live scan observer and PR #13's protected Windows
  scans and local-only candidate discovery. The cooperative walker checks for
  cancellation and deadlines during directory enumeration.
- Hardens iCloud eviction planning and execution with bounded work and
  revalidation before eviction.
- Counts protected local scan skips by reason. A deliberately skipped symlink
  no longer marks its parent folder partial or fills the bounded issue list.
- Cleanup candidates and removal plans reject non-Unicode paths during JSON
  serialization so executable path identity is preserved. Scan reports can
  still show lossy display paths.
- Carries forward the M2 shared store, its writer lease, per-consumer
  `SearchScope`, and the Node `openShared`, `openClient` and `openReadOnly`
  factories. Shared query scope applies before candidate limits. Status and
  counts reflect consumer visibility, with daemon status restricted to its
  current configured roots.
- Bounds shared SQLite reads with cancellation, a deadline and a VM work
  limit. Store-wide diagnostics use an explicit local maintenance handle.
  CLI status honors a supplied `--root` without registering it.
- Each SQLite lock retry checks the remaining read window and cancellation.
  Shared status reads phase before bounded visible counts. Incomplete counts
  carry a lower-bound marker in the Rust, CLI, daemon and Node interfaces.

## v0.5.0 history

The annotated tag object `f31518a` points to commit `1677590`. That revision
already includes M1 (`e164d67`, bounded query shape and latency work) and M2
(`2a12df3`, the shared v3 store, bundled rusqlite `=0.40.2`, descriptor-safe VFS
and legacy import). The original roadmap associated v0.5.0 with M1 and v0.6.0
with M2. The v0.6.0 repository release instead records the convergence of all
three development lines. The Cargo package for `kuntu-scan` carries the public
PR #9 version bump to `0.3.1`.
