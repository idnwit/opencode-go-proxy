# 03 — Two-binary deployment

Status: superseded by `04-three-service.md`
Owns: nothing — retained as history of the intermediate design

Superseded. The operator refined the two-binary split into a three-service
separation: the inference proxy no longer owns account or usage state at
all, and the member and machine admin APIs moved to the account service.
Read `04-three-service.md` and `../specs/core/06-account-service.md`.
