#!/usr/bin/env bash
set -Eeuo pipefail

frontend_image=${1:-wasm-pdf-frontend:ci}
backend_image=${2:-wasm-pdf-backend:ci}
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo"

for command in docker curl jq node qpdf pdftotext pdftoppm; do
  command -v "$command" >/dev/null
done
node -e 'if (typeof WebSocket !== "function") throw Error("Node.js 22+ is required")'
browser=${BROWSER_BIN:-google-chrome}
command -v "$browser" >/dev/null

# Isolate every run from development and production databases and containers.
mkdir -p "$repo/target"
work_dir=$(mktemp -d "${RUNNER_TEMP:-$repo/target}/browser-e2e.XXXXXX")
prefix="wasm-pdf-browser-e2e-$$"
network="$prefix-network"
postgres="$prefix-postgres"
backend="$prefix-backend"
frontend="$prefix-frontend"
cleanup() {
  local result=$?
  if (( result != 0 )); then
    docker logs --tail 30 "$backend" >&2 || true
    docker logs --tail 20 "$frontend" >&2 || true
  fi
  docker rm -fv "$frontend" "$backend" "$postgres" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  rm -rf -- "$work_dir"
}
trap cleanup EXIT

random_secret() {
  node -e 'process.stdout.write(require("node:crypto").randomBytes(32).toString("hex"))'
}
owner_password=$(random_secret)
runtime_password=$(random_secret)
jwt_secret=$(random_secret)
runtime_user=pdf_editor_runtime_e2e
postgres_image=$(docker compose config --format json | jq -er '.services.postgres.image')
port=$(node --input-type=module -e '
  import { createServer } from "node:net";
  const server = createServer();
  server.listen(0, "127.0.0.1", () => {
    process.stdout.write(String(server.address().port));
    server.close();
  });
')
origin="http://localhost:$port"

docker network create "$network" >/dev/null
docker run --detach --name "$postgres" --network "$network" --network-alias postgres \
  -e POSTGRES_DB=pdf_editor -e POSTGRES_USER=pdf_editor \
  -e POSTGRES_PASSWORD="$owner_password" \
  --security-opt no-new-privileges:true "$postgres_image" >/dev/null

for _ in $(seq 1 60); do
  if docker exec "$postgres" pg_isready -h 127.0.0.1 -U pdf_editor -d pdf_editor >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
docker exec "$postgres" pg_isready -h 127.0.0.1 -U pdf_editor -d pdf_editor >/dev/null

database_job() {
  docker run --rm --network "$network" \
    --read-only --tmpfs /tmp:size=16m,mode=1777 --cap-drop ALL \
    --security-opt no-new-privileges:true \
    -e APP_ENV=test -e DATABASE_HOST=postgres -e DATABASE_NAME=pdf_editor \
    -e DATABASE_USER=pdf_editor -e DATABASE_PASSWORD="$owner_password" \
    -e DATABASE_MAX_CONNECTIONS=2 -e RUST_LOG=backend=warn "$@"
}
database_job -e RUN_MIGRATIONS=true "$backend_image" migrate
database_job -e RUN_MIGRATIONS=false -e DATABASE_RUNTIME_USER="$runtime_user" \
  -e DATABASE_RUNTIME_PASSWORD="$runtime_password" "$backend_image" provision-database-role

docker run --detach --name "$backend" --network "$network" --network-alias backend \
  --read-only --tmpfs /tmp:size=16m,mode=1777 --cap-drop ALL \
  --security-opt no-new-privileges:true \
  -e APP_ENV=test -e DATABASE_HOST=postgres -e DATABASE_NAME=pdf_editor \
  -e DATABASE_USER="$runtime_user" -e DATABASE_PASSWORD="$runtime_password" \
  -e DATABASE_MAX_CONNECTIONS=4 -e RUN_MIGRATIONS=false \
  -e JWT_SECRET="$jwt_secret" -e COOKIE_SECURE=true \
  -e WEBAUTHN_RP_ID=localhost -e WEBAUTHN_RP_ORIGIN="$origin" \
  -e EMAIL_DELIVERY_ENABLED=false -e RUST_LOG=backend=warn "$backend_image" >/dev/null

docker run --detach --name "$frontend" --network "$network" \
  --publish "127.0.0.1:$port:8080" --read-only --tmpfs /tmp:size=32m,mode=1777 \
  --cap-drop ALL --security-opt no-new-privileges:true "$frontend_image" >/dev/null

for _ in $(seq 1 60); do
  if curl --fail --silent --max-time 2 "$origin/health/ready" >/dev/null; then
    break
  fi
  sleep 1
done
curl --fail --silent --show-error --max-time 2 "$origin/health/ready" >/dev/null

BROWSER_BIN="$browser" node scripts/browser-e2e/run.mjs "$origin" "$work_dir"
