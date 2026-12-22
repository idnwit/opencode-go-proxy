# ocp-upstream-http

HTTP transport mechanics shared by the provider adapters under `crates/upstream/`.

## Design

This crate holds only rules that every provider follows the same way:

| Part | Rule |
|---|---|
| client | rustls, 10 s connect timeout, no total timeout |
| configuration | structural base-URL and user-agent checks |
| request headers | pass-through minus managed names, chained user agent, `identity` encoding |
| responses | hop-by-hop header removal, bounded body reads, raw streaming exchange |
| failures | connect and timeout errors are `Unreachable`; every other transport error is `MalformedResponse` |

Everything a provider decides stays in its adapter: status classification, managed header names, credential injection, path mapping, default URLs, endpoint timeouts, and public error types.
Duplicate a rule in an adapter rather than add a flag here when providers differ.

The crate names `reqwest` types, so it is an adapter part, not a kit. Only provider adapters use it; the `upstream` composite does not export it.

## Tested behaviors

- Base URLs normalize trailing slashes; other schemes, userinfo, query, and fragment components reject.
- Empty user agents and control bytes reject.
- Endpoint mapping sees the path without its query, and the query survives.
- Managed headers drop, repeated pass-through headers survive, and invalid names reject.
- `identity` replaces every client encoding preference.
- A credential that cannot form a header is an invalid credential.

Body bounds, header stripping, streaming, and cancellation are tested against a socket server in `opencode-go`.
