# opencode-go-proxy

A modular Rust proxy for coding inference providers.

It fronts a pool of **opencode-go** subscription keys, rotates them across internal company users, and meters per-user usage. The long-term goal is one stable inference edge for the company: agents connect unchanged, credentials stay isolated, and usage is accountable per person.

Status: bootstrap. This repository currently contains project rules, initial documentation structure, and a minimal Rust package.

## Goals

- Serve coding agents (Claude Code, Codex, Pi, Hermes) through pass-through Anthropic Messages, OpenAI Responses, and OpenAI Chat Completions endpoints.
- Rotate a pool of upstream opencode-go keys with session stickiness and failover.
- Issue internal downstream keys to company members and attribute usage per user.
- Meter tokens and cost from upstream responses without storing prompt content.
- Expose admin endpoints for user provisioning, pool status, and usage statistics.
- Keep provider credentials out of logs, errors, tests, and commits.

## Non-goals

- The proxy does not run inference itself.
- The proxy does not train, fine-tune, or evaluate models.
- The proxy does not store prompts or completions by default.
- The first milestone does not guarantee compatibility with any existing API unless a spec says so.

## Target architecture

```mermaid
flowchart LR
    Agent[Coding agent] --> Ingress[HTTP ingress adapter]
    Ingress --> Core[Proxy core]
    Core --> OpenCodeGo[opencode-go provider adapter]
    OpenCodeGo --> Upstream[opencode-go upstream]
    Core -. later .-> Other[other provider adapters]
```

### Module responsibilities

| Module | Responsibility | Must not do |
|---|---|---|
| Downstream API contract | Request, response, stream-event, and error types visible to clients | Know provider endpoints or credentials |
| Proxy core | Routing, validation, normalization, cancellation, bounded buffering, provider selection | Contain provider-specific wire logic |
| Provider contract | Minimal adapter interface and provider capability types | Depend on HTTP frameworks |
| `opencode-go` adapter | Translate between the neutral contract and opencode-go | Leak provider types into the core |
| HTTP ingress | Serve HTTP and translate transport events into core inputs | Own routing policy |
| Binary | Composition root: config, wiring, lifecycle | Implement business logic |

Concrete crates appear lazily when their first real code lands. See [docs/architecture/01-target-layout.md](docs/architecture/01-target-layout.md).

## Design rules

This repo uses the modular architecture rules copied and adapted from Lattice:

- Read [AGENTS.md](AGENTS.md) first.
- Specs come before behavior changes: [.rules/spec-first.md](.rules/spec-first.md).
- Module boundaries follow [.rules/architecture.md](.rules/architecture.md) and [BRICKIE.md](BRICKIE.md).
- Reviews follow [.rules/review.md](.rules/review.md).

## Roadmap

| Step | Scope | Exit criteria |
|---|---|---|
| R0 | Project rules and architecture skeleton | This document, `AGENTS.md`, `.rules/`, and docs indexes exist |
| R1 | Core specs | Downstream API, key pool, accounts, metering, and admin API specs written and reviewed |
| R2 | Key pool and pass-through core | Sticky round-robin selection, failover, streaming pass-through with tests |
| R3 | Metering | Usage extraction from all three protocols, in-memory storage port |
| R4 | Admin API | User and pool provisioning, usage stats, pool status end to end |
| R5 | Console | Clerk sign-in, member token self-service, quota enforcement, usage dashboards |
| R6 | Hardening | Secret redaction, timeouts, bounded concurrency, durable storage adapter |

Exact API shapes are `TBD` until the specs land.

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
```

The bootstrap package may not use `--workspace` meaningfully until it becomes a workspace. Keep the commands unchanged so the workflow scales when crates split.

## Security baseline

- Provider tokens live only in local configuration or environment variables.
- Secrets never enter logs, panic messages, error bodies, snapshots, or tests.
- Authentication headers are redacted before any logging boundary.
- Raw prompts and completions are sensitive payloads; do not store them by default.
