# 02 — Key pool

Status: draft
Owns: upstream key selection, stickiness, and failover behavior

Abstract: The proxy rotates a pool of opencode-go keys across internal users. Sessions stick to one key to preserve upstream prompt caching. Failover before the first response byte moves the session to a healthy key. Selection among free sessions is round-robin over eligible keys.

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
2. Failure state is runtime-only; a restart clears cooldowns. Operator enablement is persisted: on boot the runtime pool seeds from every stored upstream key (not only config-seeded ones) and stored-disabled keys seed disabled, so runtime-added keys and their enablement survive restarts whenever the storage backend does.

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

1. The proxy records `usage.opencode.allowance` and upstream `/v1/usage` meter data per key when observable. Console page-load polls of `/v1/usage` (`console/06-key-pool.md`) push their successful snapshots into the selecting pool — meters feed selection, not only rendering.
2. Round-robin skips keys whose monthly or rolling meter reports `rate-limited`.
3. Meter data older than 600 seconds is stale and ignored. Failed polls never clear meters already in the pool; staleness is their only expiry. `TBD: poll upstream /v1/usage proactively, or rely on response data only?`

## Invariants

| Invariant | Check |
|---|---|
| One session id maps to at most one key at a time | stickiness unit test |
| A request never streams bytes from two keys | failover integration test |
| Disabled keys receive no traffic | admin API test |

## Open questions

- TBD: Should sticky mappings survive restarts, or is cold redistribution acceptable?
