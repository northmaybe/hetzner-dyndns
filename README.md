# hetzner-dyndns

A minimal DynDNS server for the [Hetzner Cloud DNS API](https://api.hetzner.cloud).
It exposes a single update endpoint and writes the supplied IP address(es) into a
Hetzner DNS zone. Responses follow the dyndns2 protocol, so routers such as the AVM
FRITZ!Box can use it directly.

## Transparency Notice

This project is 100% AI-generated code.

## Configuration

All configuration is via environment variables:

| Variable | Required | Default | Description |
|---|---|---|---|
| `DOMAIN` | yes | — | Hetzner zone name (e.g. `example.com`). |
| `HETZNER_API_TOKEN` | yes | — | Hetzner Cloud API token (`Authorization: Bearer`). |
| `NAMES` | no | `@` | Comma-separated record names within the zone. `@` is the apex (e.g. `@,www`). |
| `TTL` | no | `300` | TTL for created/updated records. |
| `TOKEN` | no | — | Protects the `/update` endpoint (see below). |

### `TOKEN` behaviour

- **unset** → the endpoint is open (no authentication).
- **set but empty** (`TOKEN=`) → a random token is generated and logged once at startup.
- **set to a value** → that exact value is required as the `token` query parameter.

## Endpoint

```
GET /update?token=<token>&ipv4=<ipv4>&ipv6=<ipv6>
```

All query parameters are optional:

- The given IP family is upserted for every name in `NAMES` (`ipv4` → `A`, `ipv6` → `AAAA`).
- An omitted family leaves that record type untouched (records are never deleted).
- Records are **upserted**: created if missing, updated otherwise.

`GET /health` returns `200 ok`.

### Responses (dyndns2)

| Body | HTTP | Meaning |
|---|---|---|
| `good <ip…>` | 200 | At least one record was created or changed. |
| `nochg <ip…>` | 200 | Records already matched (or nothing to update). |
| `badauth` | 401 | Missing or wrong `token`. |
| `dnserr` | 200 | A supplied IP address could not be parsed. |
| `911` | 200 | Upstream Hetzner/network error — retry later (detail is logged). |

## Run

```sh
DOMAIN=example.com \
HETZNER_API_TOKEN=xxxxxxxx \
NAMES=@,www \
TOKEN=mysecret \
cargo run
```

The server listens on `0.0.0.0:8080`.

Logging is via `tracing` at `INFO` by default. Override with `RUST_LOG`, e.g.
`RUST_LOG=debug` or `RUST_LOG=hetzner_dyndns=info,reqwest=warn`.

## Docker

A prebuilt multi-arch image (linux/amd64, linux/arm64) is published to the GitHub
Container Registry by the `.github/workflows/docker.yml` workflow on every push to
`main` and on `v*` tags:

```sh
docker run -d --restart unless-stopped -p 8080:8080 \
  -e DOMAIN=example.com \
  -e HETZNER_API_TOKEN=xxxxxxxx \
  -e NAMES=@,www \
  -e TOKEN=mysecret \
  ghcr.io/northmaybe/hetzner-dyndns:latest
```

Or build it yourself from source:

```sh
docker build -t hetzner-dyndns .
docker run -d --restart unless-stopped -p 8080:8080 \
  -e DOMAIN=example.com -e HETZNER_API_TOKEN=xxxxxxxx \
  -e NAMES=@,www -e TOKEN=mysecret \
  hetzner-dyndns
```

## FRITZ!Box setup

Under **Internet → Permit Access → DynDNS**, choose a custom provider and set the
update URL (the FRITZ!Box substitutes the `<...>` placeholders):

```
http://<host>:8080/update?token=<pass>&ipv4=<ipaddr>&ipv6=<ip6addr>
```

- **Domain name**: your hostname (informational; the zone/names come from the server config).
- **Username**: anything (unused).
- **Password**: your `TOKEN` value (substituted into `<pass>`).
