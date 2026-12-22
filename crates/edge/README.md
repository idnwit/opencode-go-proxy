# Edge

Downstream inference subsystem. It accepts inference requests, coordinates the request lifecycle, and streams upstream responses back. Admin operations live in the console htmx UI.

| Child | Responsibility |
|---|---|
| `api` | endpoint, streaming, caller-validation, usage-report, and error contracts |
| `forward` | inference forwarding lifecycle |
| `http` | HTTP transport adapter |
| `client` | console-service HTTP client implementing the validation and usage ports |
