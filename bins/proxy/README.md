# opencode-go-proxy binary

Boots the proxy process and delegates to the application library.

## Quick start

The binary owns process boot only; reusable wiring lives in `ocp-app`.

Configuration is environment-only, so the binary has no command-line arguments.
This avoids a `clap` dependency whose only value would be a help wrapper around static environment names.
The full environment contract lives in `crates/app/README.md`.

Logging uses `tracing-subscriber`; `RUST_LOG` controls filtering.

## Exit codes

| Code | Meaning |
|---:|---|
| `0` | graceful shutdown |
| `1` | HTTP serving failure |
| `2` | invalid configuration |
| `3` | adapter construction failure |
