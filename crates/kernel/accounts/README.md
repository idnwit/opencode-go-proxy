# Kernel accounts

Member, downstream-token, team, and role invariants.

## Quick start

Use the entity constructors and token hashing contract; plaintext secrets are redacted in debug output. Tokens are `ocp_` plus 32 lowercase alphanumeric characters, persisted only as SHA-256 hashes and verified in constant time.

## Tested behaviors

Token security:
- Token shape accepts exactly `ocp_` plus 32 lowercase alphanumeric characters.
- Hashing matches independently computed SHA-256 digests.
- Verification accepts exact tokens and rejects wrong valid-shape tokens.
- Constant-time equality accepts exact hashes and rejects single-bit tampering.
- Plaintext and hashes redact in debug output; masked display reveals only prefix and final four.
- Wire parse-hash-verify round-trips authenticate the created token only.

Identity and metadata:
- Token and team names enforce the 1-64 character boundary.
- Members require nonempty Clerk subject, display name, and email containing `@`.
- Member, token, team, and membership entities preserve their stored metadata.
- Account error codes remain stable.
