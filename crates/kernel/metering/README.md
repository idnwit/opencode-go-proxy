# Kernel metering

Usage normalization and append-only usage records.

## Quick start

Convert pipeline observations and attribution into [`UsageRecord`] values.

## Tested behaviors

Cost normalization:
- Decimal costs normalize exactly to micro-USD, including zero and the largest exact `u64` value.
- Sub-micro precision rounds half-up; harmless trailing zeros stay exact.
- Negative, malformed, overflowing, and rounding-overflowing cost lexemes reject.

Record construction:
- Records preserve protocol, model, all token dimensions, cost, billing source, allowance, and status.
- Records preserve timestamp, first-byte/total timing, and user/downstream-key/upstream-key/session attribution.
- Token-only observations leave cost absent.
- Incomplete streams retain absent token fields.
- Missing models reject.
- Invalid observed costs propagate as invalid usage costs.
- Metering error codes remain stable.

Usage sums:
- One record counts by status, known cost, and observed first byte; failed exchanges keep their usage but not a request.
- Merging counters adds every field and saturates.
- UTC day keys follow the calendar across leap days and year ends, parse back to midnight, and reject malformed days.
