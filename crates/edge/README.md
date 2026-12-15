# Edge

Downstream request subsystem. It accepts inference and admin requests, coordinates the request lifecycle, and streams upstream responses back.

| Child | Responsibility |
|---|---|
| `api` | endpoint, streaming-handler, and error contracts |
| `forward` | inference forwarding lifecycle |
| `admin` | machine admin operations |
| `http` | HTTP transport adapter |
