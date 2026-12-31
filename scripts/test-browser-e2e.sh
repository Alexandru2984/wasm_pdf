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
storage="$prefix-storage"
receiver_pid=
ai_pid=
cleanup() {
  local result=$?
  if (( result != 0 )); then
    docker logs --tail 30 "$backend" >&2 || true
    docker logs --tail 20 "$frontend" >&2 || true
    docker logs --tail 20 "$storage" >&2 || true
  fi
  if [[ -n $receiver_pid ]]; then
    kill "$receiver_pid" 2>/dev/null || true
    wait "$receiver_pid" 2>/dev/null || true
  fi
  if [[ -n $ai_pid ]]; then
    kill "$ai_pid" 2>/dev/null || true
    wait "$ai_pid" 2>/dev/null || true
  fi
  docker rm -fv "$frontend" "$backend" "$postgres" "$storage" >/dev/null 2>&1 || true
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
storage_key=$(random_secret)
storage_secret=$(random_secret)
webhook_signing_key=$(random_secret)
webhook_control_token=$(random_secret)
ai_provider_key=$(random_secret)
ai_control_token=$(random_secret)
storage_provider=${E2E_STORAGE_PROVIDER:-r2}
storage_region=auto
if [[ $storage_provider == s3 ]]; then
  storage_region=us-east-1
fi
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
# Bind the test receiver exclusively to this Docker bridge, without a public port.
receiver_host=$(docker network inspect --format '{{(index .IPAM.Config 0).Gateway}}' "$network")
E2E_WEBHOOK_CONTROL_TOKEN="$webhook_control_token" node scripts/browser-e2e/webhook-receiver.mjs "$receiver_host" "$work_dir/webhook.port" &
receiver_pid=$!
for _ in $(seq 1 60); do
  if [[ -s $work_dir/webhook.port ]]; then
    break
  fi
  sleep 1
done
receiver_port=$(cat "$work_dir/webhook.port")
receiver_origin="http://webhook-receiver:$receiver_port"
receiver_control="http://$receiver_host:$receiver_port"
# The OpenAI-shaped fixture is a separate isolated listener with synthetic credentials.
E2E_AI_PROVIDER_KEY="$ai_provider_key" E2E_AI_CONTROL_TOKEN="$ai_control_token" \
  node scripts/browser-e2e/ai-provider.mjs "$receiver_host" "$work_dir/ai.port" &
ai_pid=$!
for _ in $(seq 1 60); do
  if [[ -s $work_dir/ai.port ]]; then
    break
  fi
  sleep 1
done
ai_port=$(cat "$work_dir/ai.port")
ai_origin="http://ai-provider:$ai_port"
ai_control="http://$receiver_host:$ai_port"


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

# The isolated S3-compatible gateway uses fresh credentials and fixture data.
storage_image=chrislusf/seaweedfs@sha256:99e4fa17c0e5e449e75faa67957a6216b4c342f9c5ab868474c25d5f028c3aef
docker run --detach --name "$storage" --network "$network" \
  -e AWS_ACCESS_KEY_ID="$storage_key" -e AWS_SECRET_ACCESS_KEY="$storage_secret" \
  -e S3_BUCKET=pdf-history-e2e --security-opt no-new-privileges:true \
  "$storage_image" mini -dir=/data -ip.bind=0.0.0.0 -admin.allowInsecureBind=false -volume.max=4 >/dev/null
storage_ip=$(docker inspect --format '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$storage")
storage_endpoint="http://$storage_ip:8333"
storage_ready() {
  curl --fail --silent --max-time 2 --head \
    --aws-sigv4 "aws:amz:$storage_region:s3" --user "$storage_key:$storage_secret" \
    "$storage_endpoint/pdf-history-e2e" >/dev/null
}
for _ in $(seq 1 60); do
  if storage_ready; then
    break
  fi
  sleep 1
done
storage_ready

docker run --detach --name "$backend" --network "$network" --network-alias backend \
  --read-only --tmpfs /tmp:size=16m,mode=1777 --cap-drop ALL \
  --security-opt no-new-privileges:true \
  -e APP_ENV=test -e DATABASE_HOST=postgres -e DATABASE_NAME=pdf_editor \
  -e DATABASE_USER="$runtime_user" -e DATABASE_PASSWORD="$runtime_password" \
  -e DATABASE_MAX_CONNECTIONS=4 -e RUN_MIGRATIONS=false \
  -e JWT_SECRET="$jwt_secret" -e COOKIE_SECURE=true \
  -e WEBAUTHN_RP_ID=localhost -e WEBAUTHN_RP_ORIGIN="$origin" \
  -e STORAGE_ENABLED=true -e STORAGE_PROVIDER="$storage_provider" -e STORAGE_REGION="$storage_region" -e STORAGE_ENDPOINT="$storage_endpoint" \
  -e STORAGE_BUCKET=pdf-history-e2e -e STORAGE_ACCESS_KEY_ID="$storage_key" \
  -e STORAGE_SECRET_ACCESS_KEY="$storage_secret" \
  --add-host "webhook-receiver:$receiver_host" --add-host "webhook-receiver.example.test:$receiver_host" \
  -e WEBHOOKS_ENABLED=true -e WEBHOOK_SIGNING_KEY="$webhook_signing_key" \
  -e WEBHOOK_ALLOWED_ORIGINS="$receiver_origin,https://webhook-receiver.example.test" \
  --add-host "ai-provider:$receiver_host" -e AI_ENABLED=true -e RAG_ENABLED=true -e AI_PROVIDER=openai \
  -e AI_MODEL=fixture-model -e AI_API_KEY="$ai_provider_key" -e AI_TEST_ENDPOINT="$ai_origin/v1/responses" \
  -e AI_MAX_OUTPUT_TOKENS=512 -e AI_DAILY_ACCOUNT_REQUESTS=12 -e AI_DAILY_GLOBAL_REQUESTS=30 \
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

BROWSER_BIN="$browser" E2E_POSTGRES="$postgres" \
E2E_WEBHOOK_ORIGIN="$receiver_origin" E2E_WEBHOOK_CONTROL="$receiver_control" \
E2E_WEBHOOK_CONTROL_TOKEN="$webhook_control_token" \
E2E_AI_CONTROL="$ai_control" E2E_AI_CONTROL_TOKEN="$ai_control_token" node scripts/browser-e2e/run.mjs "$origin" "$work_dir"
