# ocp-internal-api

Wire types for the proxy-facing service API under `/proxy/*`, shared by the
inference proxy and the console service (`docs/specs/core/06-account-service.md`).
It carries serde wire types and the service-token type only: no business
logic, no I/O, no framework types.

## Interface

| Endpoint | Request | Response |
|---|---|---|
| `POST /proxy/auth/validate` | [`ValidateRequest`] | [`ValidateResponse`] |
| `POST /proxy/usage/report` | [`UsageReportRequest`] | [`UsageReportResponse`] |
| `POST /proxy/usage/rollup` | [`UsageRollupRequest`] | [`UsageRollupResponse`] |
| `POST /proxy/pool/sync` | [`PoolSyncRequest`] | [`PoolSyncResponse`] |

## Usage

```rust
use ocp_internal_api::{KeyHash, ValidateRequest, ValidateResponse, QuotaVerdict};

let request = ValidateRequest::new(KeyHash::from_bytes([7u8; 32]), "muse-large");
let json = serde_json::to_string(&request).unwrap();
assert!(json.contains("07070707"));

let response = ValidateResponse::known(
    "user-1".to_owned(),
    "key-1".to_owned(),
    true,
    QuotaVerdict::Allow,
);
let round_trip: ValidateResponse =
    serde_json::from_str(&serde_json::to_string(&response).unwrap()).unwrap();
assert_eq!(response, round_trip);
```

## Design

- Wire shape mirrors the kernel domain types (`UsageRecord`, `KeyStatus`, quota verdicts) but does not reuse them: kernel types stay free of serde concerns, and the wire evolves additively on its own. Consumers map between wire and domain types; that anti-corruption mapping is deliberate, not duplication.
- The contract evolves additively in v1: new optional fields may appear, existing fields never change meaning, and every type tolerates unknown fields (serde default).
- Invariant types have private fields and validated constructors: [`KeyHash`] validates its SHA-256 hex shape, [`MeterSnapshotWire`] validates `percent <= 100`.
- [`KeyMaterial`] is a secret type: it redacts `Debug` and never implements `Display`. Service tokens are validated to at least 32 characters, redact `Debug`, and compare in constant time. These types do not enforce transport security: protecting the channel is the deployer's responsibility (`docs/specs/core/06-account-service.md`).
- Pool sync carries the authoritative model-alias set as an additive optional field: `AliasWire` lists each alias id with weighted `(provider, model)` targets, and a response from a console without alias support still deserializes.

## Tested behaviors

- validate, usage-report, rollup, ops, and pool-sync payloads round-trip and tolerate unknown additive fields.
- secret-bearing key material, token, and key-hash debug output is redacted; service tokens compare in constant time.
- meter percent and invalid-credential observation invariants reject malformed wire input.
- absent optional pool-sync fields stay absent for legacy peers; the authoritative alias set round-trips, and present-empty aliases serialize explicitly.
- a target without the native-stop flag reads as on, and an explicit off survives the round trip.
- priced-model catalog entries and provider/default behavior survive wire round-trips.

## Errors

Validation failures use [`WireError`], carrying a stable `code()` for boundary logs.
