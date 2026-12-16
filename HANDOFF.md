# HANDOFF

State and instructions for the next agent continuing this project.
Read `AGENTS.md` and all of `.rules/` first — they govern everything below.
Last updated: 2026-12-16, main @ post-PR-#11.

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

- 594 workspace tests green; CI = fmt + clippy `-D warnings` + test, rust 1.94.1 pinned.
- Public repo `idnwit/opencode-go-proxy`; release-plz + musl binaries +
  `ghcr.io/idnwit/ocp-{proxy,account,console}` multi-arch images on tags.
- Real-client e2e proven: `claude --bare -p`, `codex exec`, `pi -p` through
  the proxy against a fake upstream (skipped at runtime when CLIs absent).
- Three-process smoke (`crates/app/tests/split_smoke.rs`) proves the full
  loop including thin-console admin mutations.

## Working agreements (from the operator)

- Vietnamese in chat is fine; **English only in repo files** (hard rule).
- **Spec-first**: behavior changes need spec updates in `docs/specs/` before/with code.
- PR-only to main, rebase merge, Conventional Commits.
- Fresh-context review before merge (read-only reviewer who did not see the
  implementation context); fix blockers + majors, then merge after green CI.
- **Free-model constraint: run at most ONE subagent at a time, serially.**
  Rate limits hit often; if a subagent dies mid-task, inspect the tree — work
  is usually partly there — then `resume` it (run_subagent with `resume=`).
- Every crate README needs `## Tested behaviors` (one line per proven behavior).
- Rust files: target 300 lines, ceiling 500. No `unwrap` outside tests.
- Composition: `main.rs` is pure wiring; logic lives in crates. Type-erasure
  macros (`erase_*!`) exist because `async fn` trait futures are not provably
  `Send` in generic context — a `+ Send` RPITIT refactor is a planned cleanup,
  not a bug.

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
OCP_BOOTSTRAP_ADMIN_EMAILS=you@x.com cargo run -p opencode-go-account
# terminal 2
OCP_ACCOUNT_SERVICE_URL=http://127.0.0.1:8082 OCP_SERVICE_TOKEN_PROXY=... \
cargo run -p opencode-go-proxy
# terminal 3
OCP_ACCOUNT_SERVICE_URL=http://127.0.0.1:8082 OCP_SERVICE_TOKEN_CONSOLE=... \
OCP_BOOTSTRAP_ADMIN_EMAILS=you@x.com OCP_DEV_AUTH_EMAIL=you@x.com \
cargo run -p opencode-go-console
```

Defaults: proxy 8080, console 8081, account 8082.
Client env: `ANTHROPIC_BASE_URL=http://localhost:8080/anthropic` +
`ANTHROPIC_AUTH_TOKEN=<downstream token from console Tokens page>`.

## Roadmap / next waves (operator-approved order)

1. **SSR modernization wave — sycamore for SSR** (next up). Replace
   hand-written `format!` HTML in `crates/console/web/src/pages/` with
   sycamore server-side rendering (NO client-side WASM/hydration — htmx stays
   the interaction model). Design-system components become typed Rust
   components; catalog lives in `.generated/console-design/`. Gains:
   compile-time checked templates, automatic escaping, real component reuse.
   Optionally bundle the generic-through refactor (below) in the same wave
   since both touch the web layer.
2. **Generic-through refactor** (deferrable). Replace `erase_*!` macro +
   `OpFuture` boxed closures with `+ Send` RPITIT trait bounds and static
   generics through composition; main.rs already pure wiring.
3. **R9 durable storage** — operator chose **toasty ORM** (young/alpha —
   evaluate migration path and feature coverage before committing; sqlite
   target). Storage port traits live in `crates/kernel/storage-contract`;
   `crates/storage/inmem` is the only impl today; account binary is
   restart-lossy until this lands.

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
- aarch64 musl binaries dropped — cross images' glibc too old for current
  rustc build scripts; aarch64 users take the multi-arch docker images.
- Brickie design draft: account brick modeled as one crate, not composite —
  operator decision pending in Plannotator inbox thread.

## Traps that cost time before

- `Option<Option<T>>` collapses null in serde derive — use the
  `deserialize_some` idiom to distinguish absent vs explicit null
  (done in `console_admin.rs`, reuse the helper).
- `grep -c "^error"` exits nonzero on zero matches — don't chain `&&` after it.
- `async fn` trait futures: can't `Arc<dyn Trait>`-erase them in generic
  library code — that's why erased-op closures exist at axum boundaries.
- `gh pr merge` runs before checks finish unless branch protection is set —
  wait for `gh pr checks` explicitly.
- Port 8080 is commonly occupied on the dev machine — the earlier "404" was
  another process; use `OCP_EDGE_BIND` to rebind when testing.

## Communication

Plannotator inbox thread `msg_01M9X4TC44XMZ6W9WNT2MN22HJ` is the standing
channel with the operator. Open questions live there — check
`read_thread`/`unread` rather than re-asking in chat.
