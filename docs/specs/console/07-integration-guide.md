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
   - per-harness configuration for the harnesses named in `../core/01-downstream-api.md`: Claude Code, Codex, and generic OpenAI-compatible tooling,
   - the exact downstream paths the edge serves,
   - session stickiness via `x-opencode-session`, including that the proxy synthesizes one when absent,
   - the model catalog endpoint for client-side discovery, including that clients must choose one of the operator-configured alias ids because upstream model ids are not valid downstream inference names.
4. The edge base URL renders from optional operator configuration `OCP_EDGE_PUBLIC_URL` on the console service. When unset, the page renders the literal placeholder `<edge-url>` and a note that the operator must substitute the deployed proxy address — fabricating a URL the console cannot know would be worse than an honest placeholder.
5. `OCP_EDGE_PUBLIC_URL` is display-only: it influences no request routing, validation, or auth behavior, and is validated as a structural `http`/`https` URL when present.
6. The page follows the design system (`docs/design/DESIGN.md`): document shell, sidebar navigation with the entry highlighted, code blocks for every copyable command.
