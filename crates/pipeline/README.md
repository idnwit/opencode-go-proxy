# Pipeline

Pure frame-processing subsystem. It turns transport units into forwarding, rewrite, and usage-observation actions without performing I/O.

| Child | Responsibility |
|---|---|
| `core` | frame, action, transform, and usage-observation contracts |
| `frames` | sans-I/O frame reader state machines |
| `transforms` | ingress rewrite and egress metering transforms |
| `translate` | protocol translation onto Chat Completions |
