# Architecture

Architecture docs describe how the Rust implementation realizes the specs.
Architecture docs apply specs. They never redefine behavior contracts.

| File | What |
|---|---|
| `01-target-layout.md` | Target modular crate layout and dependency direction |
| `02-transform-pipeline.md` | Forwarding mechanism: sync pure transforms over frames, rewrite stage, parse-for-metering stage |
| `03-two-binary.md` | Superseded — retained as history |
| `04-three-service.md` | Three-service deployment: proxy, account service, console |
| `05-console-rendering.md` | Console rendering with sycamore SSR, htmx boundary, typed design-system components, escaping |
