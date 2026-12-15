# Provider specs

Provider specs compose `../core/` contracts. They own provider-specific translation, capability, compatibility, and error-mapping behavior.

Provider specs never redefine provider-neutral terms. Add shared terms to `../core/00-glossary.md` first.

Resolved: the first upstream contract is `01-opencode-go.md` (pass-through of Responses, Chat Completions, and Messages).
