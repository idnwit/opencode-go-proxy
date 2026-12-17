# Console

Operator console subsystem. It serves member and admin quota, token, team, usage, and key-pool pages through server-rendered htmx views, calling account core use cases in process inside the console service.

| Child | Responsibility |
|---|---|
| `usecases` | operations, view models, and identity ports |
| `web` | server-rendered htmx HTTP adapter, including `/admin/*` |
| `clerk` | Clerk identity adapter |
