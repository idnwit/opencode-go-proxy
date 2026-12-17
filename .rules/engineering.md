# Engineering rules

## General

- Read the relevant spec before coding. Behavior not in a spec → update the spec first (`spec-first.md`).
- Smallest change that solves the task. No drive-by refactors.
- Wider cleanups go in a separate `refactor:` PR, never inside a `feat` or `fix` commit.
- Do not add dependencies without a reason in the PR description.
- Do not delete or shorten existing comments you were not asked to change.

## Rust

- Edition 2024. `cargo fmt` and `cargo clippy --workspace --all-targets --all-features -- -D warnings` must pass.
- Use plain `cargo` in CI. Locally, always use `cargo gc` (https://github.com/leostera/cargo-gc) for `run`, `test`, and `build` commands.
- Lints live in `Cargo.toml` or workspace lints once the workspace exists. Never weaken them to pass.

### Files and modules

- One `.rs` file carries one responsibility; target under 300 lines, hard ceiling 500.
- A file approaching the ceiling is split by abstraction, never arbitrarily: types in `types.rs`, the state machine in `machine.rs`, tests in `tests.rs` or a `tests/` module.
- Modules stay small and independent; a module needing "and" to describe its job is two modules.
- Re-exports gather at the crate root; deep module paths are internal structure, not public API.

### Types

- Invariant types have private fields and validated constructors. No `pub` fields on wire or state types.
- Phases, modes, provider capabilities, and outcomes are closed `enum`s, never `bool` or strings.
- Narrowest visibility first. Never widen visibility for a test.
- No speculative generics, traits, flags, or shims without a live caller.
- Secret types implement redacting `Debug` and never implement `Display` unless redacted.

### Errors

- `thiserror` in libraries, `anyhow` only in binaries.
- No `unwrap()` outside tests. `expect("why this holds")` only for a local invariant; the message is the proof.
- Never `let _ = fallible()` without a comment saying why the failure is safe to ignore.
- Errors that cross the wire or reach logs carry a stable `code() -> &'static str`.
- Errors never contain secrets, raw provider credentials, full prompts, or unredacted auth headers.

### Async and I/O

- Async runtime: `tokio` when async networking lands.
- Never block inside async. Never `block_on`. Keep sync and async code in separate modules.
- Bound every channel and buffer. Use `send().await` for backpressure.
- Use `try_send` only to shed load, and handle `Full` and `Closed` separately.
- `tokio::select!` arms are one-line calls into owner methods.
- `Drop` does only sync, infallible cleanup. Async teardown is an explicit `shutdown().await`.
- Network input is untrusted. Validate lengths, enums, content types, and provider payloads at the boundary.
- Every timeout, retry count, buffer bound, and concurrency limit is a named constant with its spec reference.

### Logging, docs, CLI

- Logs: `tracing`, not `log`, once observability lands.
- Log lifecycle, routing decisions, redacted provider status, and invalid states. No prompt or completion payloads by default.
- Every crate has a `README.md` once it exists. Crate roots include it as crate docs.
- Binary arguments: `clap` derive once configuration lands.

### Lints

Base set once lint configuration lands:

| Group | Lints |
|---|---|
| rust | `unsafe_code` (`forbid` by default), `unreachable_pub` |
| clippy | `unwrap_used`, `expect_used` outside tests, `panic`, `todo`, `unimplemented`, `dbg_macro`, `print_stdout` in libraries |

- Binaries may print operator-facing output. Libraries never print.
- `allow` needs a comment with the reason. Never `allow` crate-wide to silence one site.
- Planned dependency checks: `cargo deny check` and `cargo machete` after the first external dependency.

## Testing

- Each testable spec rule gets a test. Name tests after the rule: `cancel_upstream_when_downstream_disconnects`.
- Table-driven asserts print the case: `assert_eq!(got, want, "case={name}")`.
- Unit tests inline in `#[cfg(test)] mod tests`; move to sibling `tests.rs` past ~200 lines.
- Provider tests use recorded fixtures or in-process fake upstreams, never real provider calls in CI.
- Tests are deterministic. Seed randomness and control time.
- Streaming tests must cover ordering, cancellation, partial frames, malformed frames, and upstream disconnects.

## Commits and PRs

- Conventional Commits for **every commit** and every PR title: `feat(provider-opencode-go): map stream errors`. Subject ≤ 72 chars.
- Types: `feat` `fix` `perf` `refactor` `docs` `test` `build` `ci` `chore` `revert`. Breaking change: `!` after type/scope.
- Scope = area: `api`, `core`, `provider-opencode-go`, `http`, `config`, `observability`, `docs`, `ci`.
- Subject: lowercase start, imperative, no trailing period.
- `main` changes only through a PR. Never push to `main` directly.
- Branch names: `<type>/<short-slug>` (`feat/provider-contract`).
- Merge method: **rebase only** unless the repo owner chooses otherwise.
- Commit, push, or open PRs only when asked.

## Security

- Provider tokens, auth headers, cookies, prompts, and completions never go into logs by default.
- Secret config fields are redacted in `Debug` output.
- Test fixtures must use fake credentials.
- Never send provider credentials to a different upstream host.
- Validate upstream TLS and URL configuration explicitly when HTTP client code lands.
