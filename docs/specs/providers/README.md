# Provider specs

Provider specs compose `../core/` contracts. They own provider-specific translation, capability, compatibility, and error-mapping behavior.

Provider specs never redefine provider-neutral terms. Add shared terms to `../core/00-glossary.md` first.

Resolved: the first upstream contract is `01-opencode-go.md` (pass-through of Responses, Chat Completions, and Messages). `03-local-openai.md` is the first single-protocol provider contract.

Each provider spec declares the capability row of `../core/08-provider-routing.md` (native protocols, session semantics, cost source, meter shape, catalog shape) plus the provider's config schema field set. Provider ids are lowercase and stable: they appear in key records and alias target tuples, never as client-controlled routing prefixes.
