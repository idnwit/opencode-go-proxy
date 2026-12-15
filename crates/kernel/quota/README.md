# Kernel quota

Quota dimensions, policies, virtual composition, and enforcement.

## Quick start

Compose source policies with [`virtual_quota`], then call [`enforce`] at request start. Periods are aligned UTC calendar months via [`QuotaPeriod::containing`]; a member with zero quota sources is fully blocked, while sources carrying no finite dimension leave the member unmetered.
