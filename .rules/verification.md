# Verification

How we prove protocol, streaming, and state code correct. Applies to the components in the scope table. Elsewhere, `engineering.md` testing rules are enough.

## Rules

1. **Deterministic core.** Core routing and translation logic avoids wall-clock reads, random iteration, and unseeded randomness. Inject clocks and randomness.
2. **Invariants first.** Write the invariant in the owning spec's `## Invariants` section before code.
3. **RED before GREEN.** The test must fail on a placeholder first. Never land a red commit.
4. **Never weaken a check to pass.** No loosened assert, widened bound, deleted case, or disabled test without owner sign-off.
5. **Independent oracles.** Roundtrip, conservation, ordering, or recompute-from-scratch. Never restate the formula under test.
6. **Stub what we do not own.** Never test real upstream provider networks in CI. Use fake upstreams or recorded fixtures.
7. **Single owner.** Runtime mutable state is driven by one owner task or owner object.
8. **Cancellation is behavior.** Tests must prove downstream cancellation reaches upstream and releases resources.

## Scope

| Component | Invariants | Technique | When |
|---|---|---|---|
| Downstream request decoder | No panic on any bytes. Oversized or malformed requests fail with stable error codes | fuzz or corpus tests, golden errors | first decoder |
| Provider-neutral translation | Valid downstream requests map to valid provider requests. Unsupported capabilities fail explicitly | property-style roundtrips, contract tests | first adapter |
| Stream translation | Event order is preserved. Partial frames never emit corrupt events. Terminal errors occur exactly once | deterministic stream harness, malformed-frame corpus | first streaming adapter |
| Cancellation | Downstream disconnect cancels upstream request. No task leak after completion or cancellation | in-process fake upstream, task-count assertion | first end-to-end stream |
| Error mapping | Provider errors map to stable downstream codes. Secrets never appear in output | table tests, redaction tests | first error mapper |
| Config loading | Invalid config fails closed. Secret fields redact in debug output. Unknown fields behavior is explicit | table tests, snapshot tests without secrets | first config loader |
| No shared mutable state | No forbidden lock or unbounded channel in project code | clippy configuration and review | always after workspace lints land |

## Test evidence in READMEs

- Every crate README carries a `## Tested behaviors` section once the crate has tests.
- The section lists representative test cases in one line each — behavior names, not test function names — grouped by theme when long. Aim for 5-12 lines: proof coverage at a glance, not an exhaustive index.
- Update it in the same commit as the tests it describes. A test that cannot be named in one honest line is too vague — split or rename it.
- Reviewers read this section first to judge what the crate proves and what it does not.

## CI

- Tests must run without network access to real providers.
- Recorded fixtures use fake credentials and redacted payloads.
- Fuzz or corpus tests become required once request decoding lands.
