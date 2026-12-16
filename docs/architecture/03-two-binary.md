# 03 — Two-binary deployment

Status: draft
Owns: how the console becomes a separate process from the inference proxy

## Decision context

Operator decision: the proxy and the console ship as two binaries. The
single-process composition remains for development and tests. The central
question is how the console reads and mutates state owned by the proxy
process.

## Constraints

- Single-owner state (`.rules/verification.md`): usage records, quota
  policies, tokens, teams, and the live key pool have exactly one writer —
  the proxy process. A shared database with two writers violates this.
- The live key pool exists only in the proxy process; pool mutations and
  meter propagation must reach it.
- The console already speaks to ports, not concrete storage; its usecases
  are thin orchestration over them.

## Design

The console is a thin client of the proxy over HTTP:

1. The proxy exposes two HTTP surfaces on its edge listener:
   - the **machine admin API** (existing, `core/05-admin-api.md`) for fleet
     and pool operations, extended where console admin screens need more;
   - a new **member API** (`/member/*`) for self-service: own usage views,
     own tokens create/list/revoke, own quota view, own team memberships.
2. Console authentication stays in the console binary (Clerk or dev mode).
   After verifying a session, the console calls the proxy member API with a
   service credential plus the verified member identity in a signed or
   trusted-header form (`TBD:` exact mechanism — static service token plus
   `x-ocp-member` header over loopback/mtls is the leaning).
3. Admin screens call the machine admin API with admin service credentials.
4. Storage adapters stay inside the proxy process. Durable storage, when it
   lands, is a proxy-internal detail and does not change the console.

## Consequences

- The member API is a new normative surface and gets its own spec
  (`core/06-member-api.md`) before implementation.
- Console usecases change implementation, not shape: the same port traits,
  now backed by HTTP client adapters instead of in-process storage. This
  validates the ports-and-adapters investment.
- Latency: every console view adds one loopback or LAN hop; acceptable for
  an admin console, noted as a non-goal to optimize in v1.
- The single-binary composition remains the default for dev and e2e tests;
  the two-binary path gets its own smoke coverage once implemented.

## Open questions

- `TBD:` service credential mechanism between console and proxy.
- `TBD:` does the member API also serve the member-facing inference token
  validation path, or does the edge keep validating tokens directly from
  storage (current leaning: keep direct — hot path must not add hops).
