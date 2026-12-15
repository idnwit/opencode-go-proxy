# Kernel accounts

Member, downstream-token, team, and role invariants.

## Quick start

Use the entity constructors and token hashing contract; plaintext secrets are redacted in debug output. Tokens are `ocp_` plus 32 lowercase alphanumeric characters, persisted only as SHA-256 hashes and verified in constant time.
