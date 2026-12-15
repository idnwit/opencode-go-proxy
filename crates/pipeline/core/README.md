# Pipeline core

Defines the synchronous pure transform contract used by both forwarding directions.

## Quick start

A transform consumes one [`Frame`] and returns [`Action`] values; implementers perform no I/O. The public interface is a typed skeleton in this revision; behavior is intentionally unimplemented.

## Mock implementation

A pass-through transform that forwards every frame unchanged; useful for downstream consumers testing pipeline composition.

```rust
use ocp_pipeline_core::{Action, Frame, Transform, TransformContext};

/// Forwards every frame without inspection or mutation.
pub struct PassThrough;

impl Transform for PassThrough {
    fn transform(&mut self, frame: Frame, _context: &TransformContext) -> Vec<Action> {
        vec![Action::Forward(frame)]
    }
}
```
