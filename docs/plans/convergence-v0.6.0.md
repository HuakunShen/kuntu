# Kuntu v0.6.0 convergence plan

Item #59 W1-K1 brings the public Space Lens scanner changes and the Xross
scanner and iCloud changes onto the M1/M2 engine baseline. OD-3 = B puts Xross
and Kunkun on one shared store at `~/.kuntu`. The Rust and Node contract tests
use isolated homes and separate consumers to verify that boundary.

| Line | Revision | Contents |
| --- | --- | --- |
| C | `1677590` | M1 `e164d67`, M2 `2a12df3`, and internal SSD gate correction |
| B | `6863712` | Cooperative scan `0abcd37`, progress hardening `dca9814`, bounded scan and iCloud hardening |
| A | `6fc81ea` → `29245f61` | Public PR #9 (`607360a`, `3c7cbdf`), #10 (`e22e1b4`), #12 (observer), and #13 (protected Windows scans and local-only candidates) |

## Execution

1. Run RED tests on C for the cooperative public API, protected scan folder
   completeness, and the serialized skip breakdown. Check M2 read/write and
   consumer isolation contracts.
2. Merge B first, preserving the symlink follow policy and dirty repository
   scan on C. Resolve the scanner, cleanup imports and crate export conflicts.
3. Merge A from a temporary ref fetched from the local Space Lens vendor repo.
   Keep both the protected local scan API and the generic cooperative scan API.
4. Run the locked workspace suite, Node addon build and smoke, four-host
   contract test, and release-mode 100k query latency assertions. Record
   benchmark measurements in `docs/perf/v0.6.0.json`. The 1M internal SSD
   verification belongs to the Owner release stage.
5. Commit the candidate on `converge/v0.6.0` and request independent
   `gpt-6.2-sol` read-only final review through Xross Dev. A GO is required
   before locally fast-forwarding `main` and creating the tag. The Owner
   pushes both refs.

## RED evidence on C

| Contract | Result |
| --- | --- |
| `cancelled_scan_admits_no_nodes` | E0432 for the absent public `scan_directory_cooperative`, `ScanControl` and `ScanOutcome` exports |
| `skipped_symlink_keeps_nested_folder_complete` | Expected `complete`, got `partial` |
| `coverage_serializes_mixed_skips_by_reason` | Expected `{"cloud-root":1,"symlink":1}`, got JSON null |
| `shared_search_scope_excludes_another_consumers_results_and_build_state` | An unauthorized indexed root changed an empty query from `Complete` to `Building` |

## Merge decisions

- Keep B's admission, progress, cancellation, deadline and budget behavior.
  Preserve C's opt-in link classification and inode deduplication in ordinary
  and collapsed traversal, with the same `ScanOptions` field and default.
  Omitting those link semantics during conflict resolution made
  `cooperative_scan_preserves_opt_in_symlink_policy_in_collapsed_trees` fail.
- Keep C's cleanup and dirty Git repository APIs and the protected local
  scanner. Adopt the B iCloud execution changes. Export both cooperative
  entrypoints and their outcome types alongside the C exports.
- A's changes apply to the protected local scanner. Preserve its symlink
  skip and parent-state semantics separately from the generic scan tree.
  Carry forward A's own `kuntu-scan` package version since `v0.6.0` is a
  repository release tag.
- Both ordinary and early-return search paths now compute build coverage from
  the admitted root IDs. The regression test uses two consumers and a live
  writer and reader on one store. It verifies that the foreign root is
  indexed and building for its owner while it stays outside the reader's
  results and build coverage.

## Verification commands

- Set `KUNTU_TEST_DIR` to an isolated absolute scratch directory and run
  `cargo test --workspace --locked`. The M2 Rust fixtures require this
  environment variable.
- Build the native addon, run the Node tests and typecheck via
  `pnpm --dir crates/kuntu-napi test`. Build the CLI with
  `cargo build --release --locked -p kuntu-cli` and run
  `bun scripts/m2-consumer-smoke.ts` to verify a shared home and live lease
  handoff. The smoke creates an isolated directory under the system temp
  directory, prints the JSON report to stdout, and removes the fixture after
  stopping all child processes. The public Rust integration test exercises
  the cooperative scan export in the scan crate.
- The repository benchmark entrypoint is `realistic_fixture_latency_gate`.
  Set `KUNTU_BENCH_ROWS=100000` and `KUNTU_BENCH_DIR` to a fresh scratch
  directory, then run
  `cargo test --release -p kuntu-index --locked realistic_fixture_latency_gate -- --ignored --nocapture`.
  This gate checks candidate behavior and asserts the per-query latency limits.

## Round 1 candidate evidence

| Check | macOS arm64 result |
| --- | --- |
| Locked Rust workspace suite | 226 passed, 10 ignored, 0 failed |
| Scanner lint gate | `cargo clippy -p kuntu-scan --all-targets --locked -- -D warnings` passed |
| Release native addon | Node 26.13.1, 5 smoke tests passed, declarations typechecked and generated bindings matched Git |
| Four-host shared-store smoke | One store identity across CLI, daemon and both Node hosts. The first run with the old hard-coded external-disk fixture missed the six-second lease handoff gate. With isolated internal SSD scratch, two consecutive runs took 4,801 ms and 4,740 ms. |
| 100k release latency gate | All nine query classes passed. The slowest best-of-three warm time was 17.0 ms. |

## Round 2 changes

| Round 1 finding | RED evidence | Change |
| --- | --- | --- |
| K1-R1-01 | A foreign posting changed the one-hit, one-candidate-budget baseline from `Complete` to `Truncated`. | Search takes one SQLite read snapshot for configuration, enabled membership, posting probes, candidate admission and coverage. Shared posting statements join live entries and enabled membership and apply root and row visibility before either posting cap. The fetch budget only marks shared results truncated when another eligible candidate exists. Regression cases cover dense foreign names and path terms, stale posting and scope IDs, disabled and removed membership, and a mixed configuration narrowed by the requested scope. |
| K1-R1-02 | A shared reader obtained the phase of another consumer's root. Daemon status showed two roots after restarting with one. Node consumers with different permissions obtained equal union counts. | Rust root-phase and entry probes use consumer visibility. A single status statement reads membership, phase and visible entry count. The daemon limits it to its currently configured enabled roots. Node and CLI use the same status snapshot. |
| K1-R1-03 | Cancelling at the first staged entry still enumerated 32 entries. Cancelling after a failed final-root metadata call yielded success. | Both traversal paths check stop state before and after enumerating each entry, after metadata and before publishing an outcome. Cancellation and deadline tests use barriers. |
| K1-R1-04 | The candidate lacked the current public `main` tip. | Merged `29245f61c3cd1e5e0da46f296ef6dfb78234ff82` as an ancestor. PR #12's `ScanObserver` runs on the cooperative traversal and returns completed roots if interrupted. PR #13's protected Windows walker, local-only candidates and wire-path serialization are included. |

Shared queries retain the v3 schema and its term-prefix indexes. SQLite may
inspect matching posting rows from other roots while applying the join.
Only qualifying rows can enter the bounded posting windows or affect coverage
and result selection. The scope guarantee covers the returned data and
coverage; search latency still depends on the shared posting index.

### Round 2 verification

Verified source revision `b265947aee1836c82a02f253a43aeccd8f03b3df`.

| Check | Result |
| --- | --- |
| Locked workspace | macOS arm64, 239 passed, 0 failed, 10 ignored |
| Scanner | macOS strict Clippy passed, including all targets. Windows MSVC x86-64 cross-check compiled the scan crate and its tests. |
| Release CLI and NAPI | Both built. Five Node tests passed, TypeScript checks passed, and generated bindings matched Git. |
| Four-host shared-store smoke | Two runs confirmed one store identity and lease takeover in 4,770 ms and 4,747 ms. The log records both binary SHA-256 hashes. |
| Release 100k gate | All nine query classes passed. Largest best-of-three time was 10.0 ms. See [v0.6.0.json](../perf/v0.6.0.json). |
| Remote ancestry | Read-only remote check returned `29245f61` for `main`. The commit is an ancestor of this candidate. |
