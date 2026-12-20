# Architecture

Architecture docs describe how the Rust implementation realizes the specs.
Architecture docs apply specs. They never redefine behavior contracts.

| File | What |
|---|---|
| `01-target-layout.md` | Target modular crate layout and dependency direction |
| `02-transform-pipeline.md` | Forwarding mechanism: sync pure transforms over frames, rewrite stage, parse-for-metering stage |
| `03-two-binary.md` | Two-service deployment: proxy and combined console service |
| `04-three-service.md` | Superseded — retained as history |
| `05-console-rendering.md` | Console rendering with sycamore SSR, htmx boundary, typed design-system components, escaping |
| `06-timeseries-and-charts.md` | Metrics engine crate, SQL/inmem port realization, and `uPlot` chart integration |
| `07-provider-plugging.md` | Multi-provider horizontal growth: registry, capabilities, per-provider transform-chain assembly, config schema flow |
| `lock-registry.md` | Normative exhaustive registry of every scope-local lock in production code |
