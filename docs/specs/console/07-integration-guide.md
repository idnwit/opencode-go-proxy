# 07 — Integration guide page

Status: draft
Owns: the member-facing "How to use" console page

Abstract: Members need copy-pasteable instructions for pointing coding agents at the gateway edge. The console renders a static integration guide page covering token creation, per-harness configuration, and session behavior. All endpoint shapes come from `../core/01-downstream-api.md`; the page never defines protocol behavior itself.

## Rules

1. The page lives at `/how-to-use` under the member navigation section, following the same authentication and disabled-member rejection as every member page.
2. The page is static instructional content: no htmx actions, no member data beyond the edge base URL interpolation.
3. Content covers, at minimum:
   - token creation pointing at `/tokens` (member tokens are `ocp_` downstream keys per `03-member-tokens.md`),
   - the authentication shape `Authorization: Bearer <token>`, with `x-api-key: <token>` as the Anthropic-SDK alternative,
   - complete per-harness configuration for Claude Code, Codex, OpenCode, Pi, Hermes, and generic OpenAI-compatible tooling,
   - Claude Code auto mode behind the proxy, per the section below,
   - the client-visible errors a member can act on, with the action,
   - the exact downstream paths the edge serves,
   - session stickiness via `x-opencode-session`, including that the proxy synthesizes one when absent,
   - the model catalog endpoint for client-side discovery, including that clients must choose one of the operator-configured alias ids because upstream model ids are not valid downstream inference names.
4. The edge base URL renders from optional operator configuration `OCP_EDGE_PUBLIC_URL` on the console service. When unset, the page renders the literal placeholder `<edge-url>` and a note that the operator must substitute the deployed proxy address — fabricating a URL the console cannot know would be worse than an honest placeholder.
5. `OCP_EDGE_PUBLIC_URL` is display-only: it influences no request routing, validation, or auth behavior, and is validated as a structural `http`/`https` URL when present.
6. The page follows the design system (`docs/design/DESIGN.md`): document shell, sidebar navigation with the entry highlighted, code blocks for every copyable command.

## Claude Code auto mode

Facts from the Claude Code gateway documentation (`https://code.claude.com/docs/en/llm-gateway-protocol.md`, `https://code.claude.com/docs/en/auto-mode-classifier-billing.md`), fetched 2026-12-24.

| Direction | What the server-side check needs |
|---|---|
| Request | `anthropic-beta` value `dangerous-tool-use-2026-09-03` together with the `safeguards` body field |
| Response | `safeguard_results`, in the final `message_delta` event or at the top level of a non-streaming body, with tool-use ids unchanged |

1. The page states that only Claude models return `safeguard_results`.
2. The page documents `CLAUDE_CODE_AUTO_MODE_SERVER=0` and `CLAUDE_CODE_AUTO_MODE_MODEL` as the client-side fallback for other models.
3. The page states that Claude Code ends that fallback on February 16, 2027.
4. The proxy never synthesizes `safeguard_results`, because a fabricated safety verdict could let an unchecked action run.
5. The page discloses that `safeguards` carries user name, paths, and git state to the upstream provider.

## Open questions

- TBD: Which upstream providers return `safeguard_results` for Claude models through this proxy?
