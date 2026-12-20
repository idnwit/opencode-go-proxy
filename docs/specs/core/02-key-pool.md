# 02 — Key pool

Status: draft
Owns: upstream key selection, stickiness, and failover behavior

Abstract: The proxy rotates a pool of upstream keys across internal users, partitioned per provider (`08-provider-routing.md`). Sessions stick to one key to preserve upstream prompt caching. Failover before the first response byte moves the session to a healthy key. Selection among free sessions is round-robin over eligible keys.

## Key states

```mermaid
stateDiagram-v2
    [*] --> Active
    Active --> Cooldown: 429 or 5xx before first byte
    Cooldown --> Active: cooldown expires
    Active --> Disabled: admin disables
    Cooldown --> Disabled: admin disables
    Disabled --> Active: admin enables
```

| State | Eligible for new sessions | Meaning |
|---|---|---|
| Active | yes | healthy |
| Cooldown | no | recently failed; existing sticky sessions may still failover away |
| Disabled | no | operator-controlled |

1. Cooldown duration: 300 seconds after `429`; 60 seconds after `5xx` or network error. `TBD: tune with production data`
2. Failure state is runtime-only; a restart clears cooldowns. Operator enablement and key metadata are persisted by the console service and reach the proxy through pool sync (`06-account-service.md`): on boot the runtime pool seeds from the first successful sync, and stored-disabled keys seed disabled.

## Provider partitioning

1. Every key belongs to exactly one provider, fixed at creation; routing (`08-provider-routing.md`) selects the partition before selection begins.
2. All rules in this file — states, selection, failover, quota awareness — apply within one provider partition and never across partitions.
3. Round-robin cursors, cooldowns, and sticky mappings are per partition; a failover never crosses provider boundaries.

## Selection for a new session

```mermaid
flowchart TD
    Req[Request, unknown session] --> Elig[Eligible keys: Active]
    Elig -->|none| Err[PoolExhaustedError]
    Elig -->|some| RR[Round-robin cursor]
    RR --> Bind[Store sticky mapping]
```

1. New sessions pick the next Active key in round-robin order.
2. The sticky mapping expires after 3600 seconds without a request. `TBD: confirm against upstream cache lifetime`
3. Requests without any session header get a synthesized session id: `proxy-<downstream-key-id>-<hourly-bucket>`. `TBD: is per-hour synthesis the right granularity?`

## Failover

```mermaid
sequenceDiagram
    participant P as Proxy
    participant K1 as Upstream key A
    participant K2 as Upstream key B
    P->>K1: request
    K1-->>P: 429 (no body bytes)
    Note over P: key A → Cooldown, re-sticky session
    P->>K2: same request
    K2-->>P: 200 stream
    P-->>P: forward as normal
```

1. Failover happens only when zero response bytes have arrived from upstream.
2. Failover triggers on `429`, `5xx`, and connection errors; never on `4xx` other than `429`.
3. The sticky mapping moves to the failover key immediately.
4. At most 3 keys are tried per request; the last error passes through unchanged.
5. `401` or `403` from upstream disables the key until an admin re-enables it: the credential itself is invalid.

## Quota awareness

1. Meter polling, catalog refresh, and free-model derivation are provider behavior (`08-provider-routing.md`); the pool consumes provider-neutral meter snapshots and free-model sets. Snapshots also ride pool sync reports (`06-account-service.md`) so the console service can render them.
2. Round-robin skips keys whose monthly or rolling meter reports `rate-limited`, except for free models. Providers with no meters never skip on this rule.
3. Meter data older than 600 seconds is stale and ignored. Failed polls never clear meters already in the pool; staleness is their only expiry. `TBD: poll interval per key`
4. Each key carries an operator-controlled `free_models_enabled` flag (default `true`): when disabled, the key receives no free-model traffic; when enabled, free-model selection prefers non-rate-limited `Active` keys first and falls back to `Active` keys whose meters report `rate-limited` (still excluding `Disabled` and `Cooldown` keys).

## Availability signals

1. Providers normalize quota or balance evidence into a provider-neutral availability signal with an observation timestamp. Provider adapters own billing-specific interpretation; the pool never compares currencies or branches on provider ids.
2. A fresh available signal permits selection subject to lifecycle and quota rules; a fresh unavailable signal skips the key without disabling it. Polling continues so replenishment restores eligibility automatically.
3. Unknown signals (no successful observation yet) and stale signals (age at least 600 seconds) do not exclude a key. Requests may try it; upstream errors retain the ordinary cooldown and failover behavior.
4. Unsupported means the provider exposes no availability API, not that a poll failed. Such keys use lifecycle and request outcomes only. Failed polls preserve the last successful observation and never disable a key.
5. Console views distinguish unsupported, unknown, fresh, and stale evidence. Balance amounts retain their original currency; different currencies are never summed.

## Invariants

| Invariant | Check |
|---|---|
| One session id maps to at most one key at a time | stickiness unit test |
| A request never streams bytes from two keys | failover integration test |
| Disabled keys receive no traffic | console key-pool test |

## Open questions

- TBD: Should sticky mappings survive restarts, or is cold redistribution acceptable?
