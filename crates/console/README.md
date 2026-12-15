# Console

Operator web subsystem. It serves member and admin quota, token, team, and usage pages through server-rendered htmx views.

| Child | Responsibility |
|---|---|
| `usecases` | operations, view models, and identity ports |
| `web` | server-rendered htmx HTTP adapter |
| `clerk` | Clerk identity adapter |
