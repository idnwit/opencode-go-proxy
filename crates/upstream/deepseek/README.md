# ocp-upstream-deepseek

DeepSeek upstream HTTP adapter implementing the provider boundary of
`docs/architecture/07-provider-plugging.md` against the wire facts of
`docs/specs/providers/02-deepseek.md`.

Owns: bearer-auth HTTP transport for the three protocol families, meterless
usage answers, byte-identical catalog pass-through, and price-list cost
completion through the usage-extension port with exact decimal arithmetic.

## Tested behaviors

- Per-key config validates its schema and exact decimal prices.
- Cost completes from the price list for streamed and non-streamed bodies; peak hours cost twice off-peak.
- Cached input bills at the hit rate and is subtracted from the miss count.
- Unpriced models yield absent cost, never a guess.
- Configured prices replace the matching published rates.
- Downstream paths map to the `/v1`-less upstream paths.
- Usage answers are meterless; malformed balance payloads never become available.
- Requests always ask for `identity` encoding, so metering reads plain bytes.
