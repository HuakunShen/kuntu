# Kuntu v0.6.0 convergence plan

Item #59 W1-K1 brings the public Space Lens scanner changes and the Xross
scanner and iCloud changes onto the M1/M2 engine baseline. OD-3 = B puts Xross
and Kunkun on one shared store at `~/.kuntu`. The Rust and Node contract tests
use isolated homes and separate consumers to verify that boundary.

| Line | Revision | Contents |
| --- | --- | --- |
| C | `1677590` | M1 `e164d67`, M2 `2a12df3`, and internal SSD gate correction |
| B | `6863712` | Cooperative scan `0abcd37`, progress hardening `dca9814`, bounded scan and iCloud hardening |
| A | `6fc81ea` | Public PR #9 (`607360a`, `3c7cbdf`) and PR #10 (`e22e1b4`) |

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

## Candidate evidence

| Check | macOS arm64 result |
| --- | --- |
| Locked Rust workspace suite | 226 passed, 10 ignored, 0 failed |
| Scanner lint gate | `cargo clippy -p kuntu-scan --all-targets --locked -- -D warnings` passed |
| Release native addon | Node 26.13.1, 5 smoke tests passed, declarations typechecked and generated bindings matched Git |
| Four-host shared-store smoke | One store identity across CLI, daemon and both Node hosts. The first run with the old hard-coded external-disk fixture missed the six-second lease handoff gate. With isolated internal SSD scratch, two consecutive runs took 4,801 ms and 4,740 ms. |
| 100k release latency gate | All nine query classes passed. The slowest best-of-three warm time was 17.0 ms. Full measurements are in [v0.6.0.json](../perf/v0.6.0.json). |
