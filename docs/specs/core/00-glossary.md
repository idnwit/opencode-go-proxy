# 00 — Glossary

Status: draft
Owns: shared product and protocol vocabulary

Abstract: This file defines the terms used by all proxy specs. Add new concepts here before using them elsewhere.

| Term | Meaning |
|---|---|
| Downstream client | The coding agent or tool that calls the proxy |
| Upstream provider | An external inference service the proxy calls (opencode-go, deepseek, …) |
| Provider id | Opaque lowercase identifier naming one upstream provider kind in the pool |
| Provider adapter | The isolated module owning all provider-specific behavior behind the core/provider boundary (`08-provider-routing.md`) |
| Model alias | The only client-facing inference model id; resolves to one weighted provider target |
| Target | One `(provider id, upstream model id)` pair an alias resolves to |
| Target weight | Relative integer weight of one target within an alias |
| Affinity key | Stable per-session input to deterministic target selection |
| Effective share | Target weight divided by the weight sum of available targets |
| Native protocol | A downstream protocol family a provider serves without translation |
| Protocol translation | Provider-adapter conversion between a downstream protocol family and a provider-native one |
| Provider config | Per-key JSON validated against the provider adapter's published schema |
| Internal user | A company member with a downstream key issued by the proxy |
| Downstream key | Secret (`ocp_…`) authenticating an internal user to the proxy |
| Upstream key | opencode-go credential (`oc_sk_…`) held by the proxy in its pool |
| Key pool | The set of upstream keys the proxy rotates across |
| Session id | Conversation identifier, `x-opencode-session` or a native client equivalent |
| Sticky mapping | Assignment of one session id to one upstream key |
| Failover | Retrying a request on a different upstream key before any response byte |
| Metering | Extracting token and cost data from a response for usage accounting |
| Usage record | One immutable metering entry attributed to an internal user |
| Pass-through | Forwarding the wire protocol unchanged in both directions |
| Console | The server-rendered htmx web UI where members and admins manage the proxy |
| Console service | The combined process owning the console UI, account core, and durable SQLite storage |
| Account core | Provider-neutral logic for members, tokens, quotas, teams, usage records, and pool metadata |
| Member | An internal user authenticated to the console through Clerk |
| Member token | A downstream key created by a member through the console |
| Quota | A per-member monthly token limit enforced at the proxy edge |
| Team | A named group of members used to organize quota grants |
| Team membership | The bare join of one member to one team; carries no quota itself |
| Team allocation | The team policy granted individually to every member of the team |
| Quota policy | One set of quota dimensions: total cap plus optional per-model caps |
| Quota dimension | One metered axis of a policy, e.g. `total` or `models.kimi-k3` |
| Virtual quota | The dimension-wise sum of a member's private policy plus the face values of their team allocations |

| Inference request | One downstream HTTP request carrying a model conversation |
| Stream event | One ordered SSE unit of a streaming inference response |
| Proxy API | The `/proxy/*` HTTP contract between the inference proxy and the console service |
| Service token | Static bearer credential authenticating the inference proxy to the console service |
| Usage report | One usage record submission from the proxy to the console service |
| Pool sync | The periodic bidirectional reconciliation of key pool state between proxy and console service |
| Pool runtime registry | Last-known proxy pool runtime state and meters stored from pool sync |

## Open questions

- TBD: none
