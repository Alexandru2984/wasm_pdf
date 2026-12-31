# Cloudflare Tunnel deployment

For a host-managed Cloudflare Tunnel, layer `compose.cloudflare.yml` after the
base and production Compose files. The override requires Compose with support
for `!override`, `!reset` and `gw_priority`. It removes Caddy, publishes the
hardened frontend on a loopback-only origin, and retains the production
migration, runtime database role, secure cookies, WebAuthn and SMTP settings.
The optional storage, AI, RAG and webhook features are disabled.

## Host prerequisites

Complete the public launch gates in [the security audit](security-audit-2026-07-14.md)
and [the disaster recovery runbook](disaster-recovery.md). Use a successful
`Test` revision and its immutable backend/frontend images. Generate independent
secrets outside the checkout. For bind-mounted Docker secrets, ensure that the
file owner matches the consuming container UID (the backend uses 65532 and
Grafana uses 472) and the secret directory is restricted to the host administrator.
Keep secret files mode 0600. A missing SMTP configuration prevents a production
backend startup.

Add the following settings to the deployment environment, alongside the required
settings in `infra/examples/deployment.env.example`. Choose unused values for
both ports and the dedicated edge subnet, and use the subnet gateway as
`EDGE_GATEWAY`.

```dotenv
ORIGIN_PORT=18910
EDGE_SUBNET=10.201.0.0/28
EDGE_GATEWAY=10.201.0.1
GRAFANA_PORT=18911
```

The edge network has higher gateway priority than the internal application
network. NGINX trusts `CF-Connecting-IP` only from the edge gateway and overwrites
`X-Forwarded-For` before invoking the backend. The origin must be accessible only
by trusted local processes and the host tunnel. Verify the actual peer address
and spoofing behavior on the target before enabling public traffic. The startup
command preserves the CSP hashes embedded in the frontend image and adds HSTS.

## Start and verify

From the release directory, define the scoped Compose command:

```bash
compose=(sudo docker compose --env-file /etc/wasm-pdf-editor/deployment.env \
  -p wasm-pdf-editor -f docker-compose.yml -f compose.production.yml \
  -f compose.cloudflare.yml)
"${compose[@]}" config --quiet
"${compose[@]}" pull
"${compose[@]}" up -d --wait
"${compose[@]}" ps -a
curl --fail http://127.0.0.1:18910/health/ready
```

Use the existing host tunnel. For locally managed ingress, the application rule
must precede the catch-all and direct the public hostname to the loopback origin:

```yaml
- hostname: pdf.example.com
  service: http://127.0.0.1:18910
  originRequest:
    httpHostHeader: pdf.example.com
    connectTimeout: 10s
```

Validate the complete tunnel ingress configuration before activating it using
its established operational procedure. Shared-tunnel activation requires a
coordinated change if reloading is unsupported. Verify HTTPS, redirects, WASM
assets, browser functionality, cookies, client IP handling, and authentication
on the public URL. Ensure Cloudflare redirects HTTP to HTTPS and preserves the
origin CSP and cross-origin isolation headers.

## Monitoring and operations

The optional `monitoring` profile supplies private Prometheus, Loki and Grafana.
The shared Docker socket collector is removed by this override to keep unrelated
container metadata outside the application. Configure scoped log collection and
required alerts before launch; Grafana remains on loopback. Existing Docker log
rotation can be used if configured by the host.

Use `"${compose[@]}" logs --tail=100` for logs and
`"${compose[@]}" restart frontend backend` to restart the application processes.
For updates, complete the mandatory encrypted backup and verify the release's
CI result before changing the two immutable image references and applying the
new release configuration with `pull` and `up -d --wait`. Keep the prior image
references and corresponding compatible configuration for rollback. Restore
those references and configuration, then run `up -d --wait` to roll back the
application only. Check readiness and the public site after either operation.
Database rollback must follow the disaster recovery runbook when required.

The existing automated VPS rollout script targets the Caddy topology. It must
be adapted and tested separately before enabling automatic deployment for this
Cloudflare configuration.
