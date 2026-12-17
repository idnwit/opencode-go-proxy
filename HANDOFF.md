# HANDOFF

State and instructions for the next agent continuing this project.
Read `AGENTS.md` and all of `.rules/` first — they govern everything below.
Last updated: 2026-12-17, `refactor/generic-through` (PR #13 open).

## What this is

Multi-tenant key-pool gateway for **opencode-go** coding inference.
Three services, all in this workspace:

```
opencode-go-proxy    thin routing edge; NO storage, NO key material in config
opencode-go-account  owns members/tokens/quotas/usage/key metadata + meters
opencode-go-console  thin SSR client (axum + htmx, hand-rendered HTML)
```

Wire between them: `crates/internal-api` (contract) + `crates/internal-client`
(remote adapters). Inter-service auth = static bearer service tokens, one per
pair (`OCP_SERVICE_TOKEN_PROXY`, `OCP_SERVICE_TOKEN_CONSOLE`, >=32 chars).
Console passes `x-ocp-member` trusted header; roles resolved server-side only.

## Verified state

- 736 workspace tests green; CI = fmt + clippy `-D warnings` + test, rust 1.95.0 pinned.
- Public repo `idnwit/opencode-go-proxy`; release-plz + musl binaries +
  `ghcr.io/idnwit/ocp-{proxy,account,console}` multi-arch images on tags.
- Real-client e2e proven: `claude --bare -p`, `codex exec`, `pi -p` through
  the proxy against a fake upstream (skipped at runtime when CLIs absent).
- Three-process smoke (`crates/app/tests/split_smoke.rs`) proves the full
  loop including thin-console admin mutations.
- Wave state: wave 1 sycamore SSR is PR #13 (`feat/console-sycamore-ssr`,
  CI green). Wave 2 generic-through is local commit `c3b1fea`. Wave 3 SQLite
  storage plus wave 1/2/3 fresh-review fixes are uncommitted on
  `refactor/generic-through`; re-run verification, then commit/push on
  operator direction.

## Working agreements (from the operator)

- Vietnamese in chat is fine; **English only in repo files** (hard rule).
- **Spec-first**: behavior changes need spec updates in `docs/specs/` before/with code.
- PR-only to main, rebase merge, Conventional Commits.
- Fresh-context review before merge (read-only reviewer who did not see the
  implementation context); fix blockers + majors, then merge after green CI.
- **Subagent rate limits:** the operator allowed multiple subagents, but
  provider rate limits still hit. Keep batches small; if an agent dies
  mid-task, inspect the tree — work is usually partly there — then resume it.
- The operator approved bumping Rust to 1.95.0 for toasty 0.7.0. Update
  `rust-toolchain.toml`, CI workflows, and `Dockerfile` together.
- Every crate README needs `## Tested behaviors` (one line per proven behavior).
- Rust files: target 300 lines, ceiling 500. No `unwrap` outside tests.
- Composition: `main.rs` is pure wiring; logic lives in crates. Ports use
  static generics over `+ Send` RPITIT traits. Do not reintroduce
  `erase_*!` macros or boxed op closures.

## Verify before every PR

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
```

## Runbook (local, dev auth)

```sh
# terminal 1
OCP_SERVICE_TOKEN_PROXY=<48+ chars> OCP_SERVICE_TOKEN_CONSOLE=<48+ chars> \
OCP_ADMIN_KEYS=<16+ chars> OCP_UPSTREAM_KEYS=oc_sk_... \
OCP_BOOTSTRAP_ADMIN_EMAILS=you@x.com \
OCP_ACCOUNT_DB_PATH=./ocp-account.sqlite cargo run -p opencode-go-account
# terminal 2
OCP_ACCOUNT_SERVICE_URL=http://127.0.0.1:8082 OCP_SERVICE_TOKEN_PROXY=... \
cargo run -p opencode-go-proxy
# terminal 3
OCP_ACCOUNT_SERVICE_URL=http://127.0.0.1:8082 OCP_SERVICE_TOKEN_CONSOLE=... \
OCP_BOOTSTRAP_ADMIN_EMAILS=you@x.com OCP_DEV_AUTH_EMAIL=you@x.com \
cargo run -p opencode-go-console
```

Defaults: proxy 8080, console 8081, account 8082. Account SQLite path
defaults to `ocp-account.sqlite`; the container image uses `/data/account.sqlite`.
Client env: `ANTHROPIC_BASE_URL=http://localhost:8080/anthropic` +
`ANTHROPIC_AUTH_TOKEN=<downstream token from console Tokens page>`.

## Completed waves (operator-approved order)

1. **SSR modernization — sycamore for SSR** (PR #13). Console pages, fragments,
   and shell render through compile-time sycamore 0.9.4 SSR templates with
   typed components; no WASM/hydration feature, htmx stays the interaction
   model. `ssr::strip_hydration_artifacts` removes numeric `data-hk` keys and
   marker comments; raw-text `<script>`/`<style>` bodies pass verbatim.
2. **Generic-through refactor** (`c3b1fea`). Replaced `erase_*!` macros and
   boxed op closures with `+ Send` RPITIT ports and static generics through
   composition; `main.rs` stays pure wiring.
3. **R9 durable storage** (working tree). `crates/storage/sqlite` implements
   account, usage, quota, and key-pool ports with toasty 0.7.0 SQLite.
   The account binary uses `OCP_ACCOUNT_DB_PATH`; boot seeding validates the
   full positional `boot-key-N` plan and applies it as one atomic batch.
   Enablement, last-enablement instants, and disable causes persist;
   invalid-credential latches are atomic and never override manual disables.
   Team names are unique in both adapters. Schema preflight validates exact
   tables, columns, nullability, keys, and unique indexes; new DB files are
   mode `0600` and too-open existing files fail closed on Unix. Usage dedupe
   is storage-enforced: duplicate record ids return `StorageError::Conflict`
   and store nothing; reporting treats conflict as idempotent success.
   Remaining TBDs: usage retention, schema migration beyond the initial
   schema, and in-memory dedupe retention limits.

Next candidates: R10 hardening (bounded report queue, audit log, meter
concurrency).

## Known deferred items (choose deliberately, don't rediscover)

- `edit_team_policy`: no op/route exists anywhere (create-team is the only
  policy input). Add if needed.
- Usage-report sink spawns a task per record — should be a bounded queue
  under outage pressure (`internal-client/src/report.rs`).
- Meter polling sequential per round — bounded concurrency candidate.
- `member_usage` endpoint scans at most 10k records (documented undercount).
- Dashboard trailing-window `to` truncates to whole seconds — records in the
  last <1s can fall outside; needs a spec decision (half-open vs inclusive).
- Dashboard `last_used` only updates via validate (remote path fixed in
  wave-3 fixes; touch is best-effort).
- SQLite usage retention and schema migration beyond the initial schema stay
  `TBD:` in specs; toasty 0.7.0 has no automatic migration path here yet.
- aarch64 musl binaries dropped — cross images' glibc too old for current
  rustc build scripts; aarch64 users take the multi-arch docker images.
- Brickie design draft: account brick modeled as one crate, not composite —
  operator decision pending in Plannotator inbox thread.

## Traps that cost time before

- `Option<Option<T>>` collapses null in serde derive — use the
  `deserialize_some` idiom to distinguish absent vs explicit null
  (done in `console_admin.rs`, reuse the helper).
- `grep -c "^error"` exits nonzero on zero matches — don't chain `&&` after it.
- Port futures use `+ Send` RPITIT traits and static generics through
  composition. Boxed `async fn`/`Arc<dyn Trait>` erasure across generic
  library code was removed; keep new ports generic instead.
- `toasty::Db::push_schema()` is not idempotent on reopen (it panics when
  tables already exist). `SqliteStorage::open` preflights exact tables,
  columns, nullability, primary keys, and unique indexes before skipping
  creation; update that check when models change. On Unix, existing DB files
  must be mode `0600`; group/other permissions fail closed.
- `sycamore = "=0.9.4"` is pinned exactly because hydration stripping targets
  its numeric `data-hk` keys and marker comments. Re-run SSR tests on any bump.
- `gh pr merge` runs before checks finish unless branch protection is set —
  wait for `gh pr checks` explicitly.
- Port 8080 is commonly occupied on the dev machine — the earlier "404" was
  another process; use `OCP_EDGE_BIND` to rebind when testing.

## Communication

Plannotator inbox thread `msg_01M9X4TC44XMZ6W9WNT2MN22HJ` is the standing
channel with the operator. Open questions live there — check
`read_thread`/`unread` rather than re-asking in chat.
