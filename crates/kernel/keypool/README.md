# Kernel keypool

Sticky upstream-key selection, cooldown, and failover state machine.

## Quick start

Create a [`KeyPool`], call selection for a session, and report failures as pure inputs. The public interface is a typed skeleton in this revision; behavior is intentionally unimplemented.
