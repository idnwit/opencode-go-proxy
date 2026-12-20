# ocp-upstream-deepseek

DeepSeek upstream HTTP adapter implementing the provider boundary of
`docs/architecture/07-provider-plugging.md` against the wire facts of
`docs/specs/providers/02-deepseek.md`.

Owns: bearer-auth HTTP transport for the three protocol families, meterless
usage answers, byte-identical catalog pass-through, and price-list cost
completion through the usage-extension port with exact decimal arithmetic.
