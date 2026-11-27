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

## Round 3 changes

| Round 2 finding | RED evidence | Change |
| --- | --- | --- |
| K1-R2-01 | Executable candidate JSON accepted a non-Unicode path whose display spelling named an existing adjacent directory. The native Linux fixture found both on-disk candidates. | Native cleanup paths stay exact in memory. Serialization rejects non-Unicode candidate and plan paths. A valid path containing a literal replacement character round-trips unchanged. Display-only reports retain their display spelling. The test never executes the plan. |
| K1-R2-02 | An expired request deadline still returned a shared miss against 50,000 foreign postings. | Shared search, status and entry metrics have a 1,500 ms deadline, clipped to the host deadline, and an approximately 8 million SQLite VM instruction budget. A progress handler checks both limits and cancellation even before SQL yields a row. Rust search loops check the same deadline between batches. A paused dense-miss query permits a concurrent writer commit, then exits on cancellation and leaves the same reader reusable. Successful misses retain the clean-scope baseline. |
| K1-R2-03 | After another consumer populated 150 rows first, the newly indexed consumer's point probe returned zero. | Shared probes count the first visible row or the first 100 visible rows, with membership filtering before the limit. Shared consumer handles refuse global generation, change polling and integrity checks. `StoreDiagnostics` is the explicit local maintenance entry point used by `kfs store doctor`. |
| K1-R2-04 | CLI `index status --root B` also printed the previous root A. | CLI status applies the current root intersection when a root is supplied. A status request does not register roots. The unqualified status command lists the consumer's enabled roots. |

The read budget interrupts SQLite between VM instructions. Busy waiting is
clipped to the remaining read window. An individual operating-system call
can still run past that window. A budget or deadline error carries no result
or coverage payload.

### Round 3 verification

The RED source is `353bf6dc0924181f28fe22ddfb4146a6cced5231`.
The focused GREEN, release builds and Windows cross-check use
`b14ee7dc423933d8932e89127e3f32b32db62032`. The final workspace, Clippy
and benchmark logs use `7dc6f455bfa0a4842c1c29c50f66eaf1866af32b`,
which adds a lint-only change to the daemon regression test.

| Check | Result |
| --- | --- |
| Cleanup identity | Native Linux RED and GREEN both exercised two real cleanup candidates distinguished by invalid bytes versus literal U+FFFD. macOS exercised the serialization refusal with a real adjacent candidate because APFS rejects the invalid name. |
| Locked workspace | 243 passed, 0 failed, 10 ignored on macOS arm64 |
| Static checks | Strict Clippy passed across the workspace. Windows MSVC x86-64 compiled the scanner and its tests. |
| Release Node addon | Five tests and TypeScript declaration checks passed. Generated bindings matched Git. |
| Four-host smoke | Two passes on one shared store with 4,626 ms and 4,623 ms lease takeover. |
| 100k release gate | Nine query classes passed. The largest best-of-three time was 10.2 ms. See [v0.6.0.json](../perf/v0.6.0.json). |

## Round 4 changes

| Round 3 finding | RED evidence | Change |
| --- | --- | --- |
| K1-R3-01 | Under a real rollback-journal exclusive lock, a query started late in the read window exceeded its deadline by 332 ms. | Budgeted operations replace the fixed SQLite timeout with a scoped busy handler. Each retry checks the same absolute deadline and cancellation, and sleeps for at most 2 ms or the remaining time. The connection restores its normal timeout and removes the progress handler when the operation ends. The regression also checks cancellation while the lock remains held and reuse of the same connection after release. |
| K1-R3-02 | With 525,000 authorized entries, both status and total count failed with `ReadBudgetExceeded`. | Status reads root metadata and phase first and keeps the same shared snapshot for the optional count. The count phase has an aggregate budget of up to 250 ms and about one million VM instructions within the original deadline. Counts inspect visible entries up to a 10,000 lower bound, and carry a completeness flag. A count budget error retains the phase rows and any counts already obtained. The large fixture checks a marked lower bound, then changes the root to mostly hidden entries and verifies both roots still report `ready` when the count budget runs out. |

Round 3's verified source is `7dc6f455bfa0a4842c1c29c50f66eaf1866af32b`,
as recorded in its logs and the Round 3 verification above.

### Round 4 verification

The RED source is `738738f67c4471887aa0b6da0a424c041467d501`.
The focused GREEN and full validation use
`286dcebda334c890d7cc3308441e3d8db4182449`.

| Check | Result |
| --- | --- |
| Actual SQLite lock | Late lock returned about 1 ms after the deadline, compared with 332 ms in RED. Cancellation returned in under 1 ms in the final focused run. The connection read successfully after the lock was released and its original timeout was restored. |
| Large shared status | 525,000 seeded entries. The visible case reported 10,000 as a lower bound. The hidden-heavy case retained both `ready` phases with incomplete counts. |
| Locked workspace | 245 passed, 0 failed, 10 ignored on macOS arm64 |
| Static checks | Strict workspace Clippy passed. Windows MSVC x86-64 compiled the scanner and its tests. |
| Release CLI and Node addon | Builds passed. Five Node tests and TypeScript declaration checks passed. The generated declarations matched the committed completeness field. |
| Four-host smoke | Two passes on one shared store with 4,768 ms and 4,764 ms lease takeover. |
| 100k release gate | Nine query classes passed. The largest best-of-three time was 9.4 ms. See [v0.6.0.json](../perf/v0.6.0.json). |
