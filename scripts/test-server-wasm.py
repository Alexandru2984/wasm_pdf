#!/usr/bin/env python3
"""Contract tests and local benchmark for Axum and the real Spin WASI component."""
import argparse
import base64
import concurrent.futures
from contextlib import closing
import hashlib
import hmac
import http.client
import json
import os
import pathlib
import platform
import re
import secrets
import signal
import socket
import statistics
import subprocess
import tempfile
import time
import uuid

ROOT = pathlib.Path(__file__).resolve().parents[1]
ME = "/api/v1/auth/me"
TELEMETRY = "/api/v1/telemetry/pdf-operations"


def command(args, *, env=None, capture=False):
    return subprocess.run(args, cwd=ROOT, env=env, check=True, text=True,
                          stdout=subprocess.PIPE if capture else None).stdout


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def request(port_number, route, *, method="GET", headers=None, body=None, timeout=40):
    with closing(http.client.HTTPConnection("127.0.0.1", port_number, timeout=timeout)) as conn:
        conn.request(method, route, body, headers or {})
        response = conn.getresponse()
        return response.status, {k.lower(): v for k, v in response.getheaders()}, response.read()


def payload(value):
    return json.dumps(value, separators=(",", ":")).encode()


def wait_ready(process, port_number, started):
    while time.monotonic() - started < 90:
        if process.poll() is not None:
            raise RuntimeError(f"server exited with {process.returncode}")
        try:
            if request(port_number, "/health/ready", timeout=1)[0] == 200:
                return round((time.monotonic() - started) * 1000, 3)
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(0.02)
    raise RuntimeError("server failed to become ready")


def launch(args, env, log, port_number):
    started = time.monotonic()
    with log.open("wb") as stream:
        process = subprocess.Popen(args, cwd=ROOT, env=env, stdout=stream,
                                   stderr=subprocess.STDOUT, start_new_session=True)
    try:
        return process, wait_ready(process, port_number, started)
    except BaseException:
        stop(process)
        raise


def stop(process):
    if process is not None and process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()


def register(native_port, name):
    status, _, body = request(native_port, "/api/v1/auth/register", method="POST",
                              headers={"content-type": "application/json"},
                              body=payload({"email": f"{uuid.uuid4()}@example.test",
                                            "display_name": name,
                                            "password": secrets.token_hex(24)}))
    assert status == 201, f"registration failed ({status})"
    return json.loads(body)


def bearer(token):
    return {"authorization": f"Bearer {token}"}


def claims(token):
    part = token.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))


def token(secret, data, alg="HS256"):
    def b64(data):
        return base64.urlsafe_b64encode(data).rstrip(b"=")
    content = b64(payload({"alg": alg, "typ": "JWT"})) + b"." + b64(payload(data))
    digest = hashlib.sha384 if alg == "HS384" else hashlib.sha256
    return (content + b"." + b64(hmac.new(secret.encode(), content, digest).digest())).decode()


def paired(ports, route, expected, **kwargs):
    results = [request(p, route, **kwargs) for p in ports]
    for status, headers, body in results:
        assert status == expected, f"{route}: expected {expected}, received {status}: {body[:300]!r}"
        assert headers.get("x-robots-tag") == "noindex, nofollow"
        assert headers.get("x-request-id"), f"missing correlation ID for {route}"
        if route == ME:
            assert headers.get("cache-control") == "no-store, max-age=0"
            assert headers.get("pragma") == "no-cache"
    return results


def identity_contract(ports, secret, sql):
    alice = register(ports[0], "WASM contract Alice")
    bob = register(ports[0], "WASM contract Bob")
    for session in (alice, bob):
        results = paired(ports, ME, 200, headers=bearer(session["access_token"]))
        assert all(json.loads(body) == {"user": session["user"]} for _, _, body in results)
    a = claims(alice["access_token"])
    b = claims(bob["access_token"])
    invalid = [
        {},
        {"authorization": "Basic abc"},
        bearer("invalid"),
        bearer("x" * 4097),
        bearer(token(secret + "wrong", a)),
        bearer(token(secret, {**a, "aud": "wrong"})),
        bearer(token(secret, {**a, "iss": "wrong"})),
        bearer(token(secret, {**a, "exp": int(time.time()) - 60})),
        bearer(token(secret, a, "HS384")),
        bearer(token(secret, {**a, "sid": b["sid"]})),
        bearer(token(secret, {**a, "ver": a["ver"] + 1})),
    ]
    for headers in invalid:
        results = paired(ports, ME, 401, headers=headers)
        assert all(json.loads(body)["error"]["code"] == "unauthorized" for _, _, body in results)
        assert json.loads(results[0][2]) == json.loads(results[1][2])
    alice_id = uuid.UUID(a["sub"])
    alice_sid = uuid.UUID(a["sid"])
    auth = bearer(alice["access_token"])
    sql(f"UPDATE users SET email_verified_at = now(), mfa_required = true WHERE id = '{alice_id}'")
    results = paired(ports, ME, 200, headers=auth)
    assert all(json.loads(body)["user"]["email_verified"] and json.loads(body)["user"]["mfa_required"]
               for _, _, body in results)
    sql(f"UPDATE users SET status = 'disabled' WHERE id = '{alice_id}'")
    paired(ports, ME, 401, headers=auth)
    sql(f"UPDATE users SET status = 'active', token_version = token_version + 1 WHERE id = '{alice_id}'")
    paired(ports, ME, 401, headers=auth)
    sql(f"UPDATE users SET token_version = token_version - 1 WHERE id = '{alice_id}'")
    sql(f"UPDATE sessions SET created_at = now() - interval '2 days', idle_expires_at = now() - interval '1 day' WHERE id = '{alice_sid}'")
    paired(ports, ME, 401, headers=auth)
    sql(f"UPDATE sessions SET idle_expires_at = now() + interval '1 day', expires_at = now() - interval '1 day' WHERE id = '{alice_sid}'")
    paired(ports, ME, 401, headers=auth)
    sql(f"UPDATE sessions SET expires_at = now() + interval '1 day', revoked_at = now() WHERE id = '{alice_sid}'")
    paired(ports, ME, 401, headers=auth)
    paired(ports, ME, 200, headers=bearer(bob["access_token"]))
    print("Identity contract: native JWTs, signature/algorithm, issuer, audience, session owner, MFA, expiration, version and revocation passed", flush=True)
    return bob["access_token"]


def metric(body, name, labels):
    for line in body.decode().splitlines():
        if line.startswith(name + "{"):
            raw, value = line.split("} ", 1)
            actual = dict(re.findall(r'(\w+)="([^"]*)"', raw))
            if actual == labels:
                return float(value)
    raise AssertionError(f"missing series {name} {labels}")


def telemetry_contract(ports, secret, sql):
    headers = {"content-type": "application/json", "x-forwarded-for": "192.0.2.21",
               "x-request-id": "server-wasm-contract"}
    normal = {"operation": "merge", "status": "success", "duration_ms": 12.5}
    results = paired(ports, TELEMETRY, 202, method="POST", headers=headers, body=payload(normal))
    assert all(h["x-request-id"] == headers["x-request-id"] for _, h, _ in results)
    paired(ports, TELEMETRY, 202, method="POST", headers=headers,
           body=payload({**normal, "status": "error", "duration_ms": 550}))
    paired(ports, TELEMETRY, 422, method="POST", headers=headers,
           body=payload({**normal, "operation": "arbitrary-label"}))
    paired(ports, TELEMETRY, 400, method="POST", headers=headers,
           body=payload({**normal, "duration_ms": -1}))
    paired(ports, TELEMETRY, 400, method="POST", headers=headers, body=b"{")
    paired(ports, TELEMETRY, 415, method="POST", body=payload(normal))
    paired(ports, TELEMETRY, 413, method="POST", headers=headers, body=b"x" * (1024 * 1024 + 1))
    # Request chunked data too: a Content-Length check alone is insufficient.
    for p in ports:
        with closing(http.client.HTTPConnection("127.0.0.1", p, timeout=40)) as conn:
            conn.request("POST", TELEMETRY, [b"x" * 65536] * 17,
                         {"content-type": "application/json"}, encode_chunked=True)
            response = conn.getresponse()
            assert response.status == 413
            response.read()
    # Both servers share a single HMAC-scoped bucket in the same PostgreSQL DB.
    # Seed the final available slot and race the two adapters against it.
    if int(time.time()) % 60 >= 54:
        time.sleep(61 - int(time.time()) % 60)
    start = int(time.time()) // 60 * 60
    ip = "192.0.2.99"
    digest = hmac.new(secret.encode(), b"pdf-editor-rate-limit-v1\0telemetry_ip\0" + ip.encode(), hashlib.sha256).hexdigest()
    sql(f"INSERT INTO rate_limit_buckets (scope_hash, category, window_start, request_count, expires_at) VALUES (decode('{digest}','hex'), 'telemetry_ip', to_timestamp({start}), 239, to_timestamp({start + 120}))")
    same = {**headers, "x-forwarded-for": ip}
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(lambda p: request(p, TELEMETRY, method="POST", headers=same, body=payload({**normal, "operation": "rotate"})), ports))
    assert sorted(status for status, _, _ in results) == [202, 429], results
    limited = next(result for result in results if result[0] == 429)
    assert int(limited[1]["retry-after"]) > 0
    assert json.loads(limited[2])["error"]["code"] == "rate_limited"
    for p in ports:
        status, response_headers, body = request(p, "/metrics")
        assert status == 200
        assert response_headers["content-type"] == "application/openmetrics-text; version=1.0.0; charset=utf-8"
        assert body.rstrip().endswith(b"# EOF")
        assert metric(body, "pdf_editor_operations_total", {"operation": "merge", "status": "success"}) == 1
        assert metric(body, "pdf_editor_operations_total", {"operation": "merge", "status": "error"}) == 1
        assert metric(body, "pdf_editor_operation_duration_seconds_count", {"operation": "merge"}) == 2
        assert abs(metric(body, "pdf_editor_operation_duration_seconds_sum", {"operation": "merge"}) - 0.5625) < 1e-8
        assert metric(body, "pdf_editor_operation_duration_seconds_bucket", {"operation": "merge", "le": "0.05"}) == 1
        assert metric(body, "pdf_editor_operation_duration_seconds_bucket", {"operation": "merge", "le": "+Inf"}) == 2
        assert metric(body, "pdf_editor_http_requests_total", {"method": "POST", "route": TELEMETRY, "status": "202"}) >= 2
        assert b"arbitrary-label" not in body and b"server-wasm-contract" not in body
    print("Telemetry contract: bounded streaming, exact histogram totals, persistent metrics and shared atomic rate limit passed", flush=True)


def timeout_contract(ports):
    def slow_body(p):
        with socket.create_connection(("127.0.0.1", p), timeout=36) as sock:
            started = time.monotonic()
            sock.sendall((f"POST {TELEMETRY} HTTP/1.1\r\nHost: localhost\r\n"
                          "Content-Type: application/json\r\nContent-Length: 100\r\n"
                          "Connection: close\r\n\r\n{").encode())
            response = http.client.HTTPResponse(sock)
            response.begin()
            assert response.status == 408, f"slow body returned {response.status}"
            response.read()
            assert 28 <= time.monotonic() - started <= 36
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(slow_body, ports))
    print("Both adapters enforce the 30-second request-body deadline", flush=True)


def health_contract(ports):
    live = paired(ports, "/health/live", 200, headers={"x-request-id": "contract-live"})
    assert live[0][2] == live[1][2] and all(h["x-request-id"] == "contract-live" for _, h, _ in live)
    for _, _, body in paired(ports, "/health/ready", 200):
        assert json.loads(body)["status"] == "ready" and json.loads(body)["uptime_seconds"] >= 0
    assert all(not body for _, _, body in paired(ports, "/health/live", 200, method="HEAD"))
    paired(ports, "/health/live", 405, method="POST")
    paired(ports, "/definitely-unmatched-user-input", 404)
    for _, headers, _ in paired(ports, "/health/live", 200, headers={"x-request-id": "invalid id"}):
        uuid.UUID(headers["x-request-id"])
    print("HTTP contract: health, methods, unknown routes, correlation IDs and noindex passed", flush=True)


def rss_kib(pid):
    """Sum current resident memory for the server and its descendants."""
    seen = set()
    def descend(process):
        if process in seen:
            return 0
        seen.add(process)
        try:
            status = pathlib.Path(f"/proc/{process}/status").read_text()
            rss = int(re.search(r"^VmRSS:\s+(\d+)", status, re.M).group(1))
            children = pathlib.Path(f"/proc/{process}/task/{process}/children").read_text().split()
            return rss + sum(descend(int(child)) for child in children)
        except (OSError, AttributeError):
            return 0
    return descend(pid)


def latency(p, route, headers, samples=100):
    values = []
    with closing(http.client.HTTPConnection("127.0.0.1", p, timeout=40)) as conn:
        for index in range(samples + 5):
            began = time.perf_counter_ns()
            conn.request("GET", route, headers=headers)
            response = conn.getresponse()
            assert response.status == 200
            response.read()
            if index >= 5:
                values.append((time.perf_counter_ns() - began) / 1e6)
    return {"samples": samples, "p50_ms": round(statistics.median(values), 3),
            "p95_ms": round(sorted(values)[int(0.95 * len(values)) - 1], 3)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--spin", default="spin", help="Spin 4.4.0 executable")
    parser.add_argument("--backend", type=pathlib.Path, default=ROOT / "target/release/backend")
    parser.add_argument("--benchmark", type=pathlib.Path, default=ROOT / "target/server-wasm-benchmark.json")
    args = parser.parse_args()
    args.backend = args.backend.resolve()
    spin_binary = str(pathlib.Path(args.spin).resolve()) if "/" in args.spin else args.spin
    spin_version = command([spin_binary, "--version"], capture=True).strip()
    assert args.backend.is_file(), "build the native backend first"
    wasm = ROOT / "target/wasm32-wasip2/release/backend_spin.wasm"
    assert wasm.is_file(), "build backend-spin for wasm32-wasip2 first"
    image = json.loads(command(["docker", "compose", "config", "--format", "json"], capture=True))["services"]["postgres"]["image"]
    db_name = f"wasm-pdf-server-wasm-{os.getpid()}"
    owner_password, runtime_password, spin_password, jwt_secret = (secrets.token_hex(32) for _ in range(4))
    native, spin = None, None
    target = ROOT / "target"
    # Isolated fixtures, not a development or production DB. Secret values are
    # generated for this run and passed only to their respective processes.
    with tempfile.TemporaryDirectory(prefix="server-wasm-", dir=target) as temp:
        work = pathlib.Path(temp)
        try:
            command(["docker", "run", "--detach", "--name", db_name, "--publish", "127.0.0.1::5432",
                     "-e", "POSTGRES_DB=pdf_editor", "-e", "POSTGRES_USER=pdf_editor",
                     "-e", f"POSTGRES_PASSWORD={owner_password}", image], capture=True)
            for _ in range(60):
                if subprocess.run(["docker", "exec", db_name, "pg_isready", "-h", "127.0.0.1", "-U", "pdf_editor"],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                    break
                time.sleep(0.25)
            else:
                raise RuntimeError("fixture PostgreSQL did not start")
            db_port = int(command(["docker", "port", db_name, "5432/tcp"], capture=True).strip().rsplit(":", 1)[1])
            env = {k: os.environ[k] for k in ("PATH", "HOME", "LANG", "LD_LIBRARY_PATH", "SSL_CERT_FILE", "SSL_CERT_DIR") if k in os.environ}
            env.update(APP_ENV="test", DATABASE_MAX_CONNECTIONS="4", RUST_LOG="backend=warn")
            owner_url = f"postgres://pdf_editor:{owner_password}@127.0.0.1:{db_port}/pdf_editor"
            runtime_url = f"postgres://wasm_runtime:{runtime_password}@127.0.0.1:{db_port}/pdf_editor?connect_timeout=5&sslmode=disable"
            command([str(args.backend), "migrate"], env={**env, "DATABASE_URL": owner_url, "RUN_MIGRATIONS": "true"})
            command([str(args.backend), "provision-database-role"], env={**env, "DATABASE_URL": owner_url,
                     "RUN_MIGRATIONS": "false", "DATABASE_RUNTIME_USER": "wasm_runtime",
                     "DATABASE_RUNTIME_PASSWORD": runtime_password})
            sql_role = (ROOT / "infra/postgres/spin-role.sql").read_text()
            command(["docker", "exec", db_name, "psql", "-U", "pdf_editor", "-d", "pdf_editor",
                     "-v", "ON_ERROR_STOP=1", "-c", sql_role], capture=True)
            command(["docker", "exec", db_name, "psql", "-U", "pdf_editor", "-d", "pdf_editor", "-v",
                     "ON_ERROR_STOP=1", "-c", f"ALTER ROLE pdf_editor_spin LOGIN PASSWORD '{spin_password}'"], capture=True)
            # The WASM adapter can resolve identity and enforce rate limits but
            # has no access to password hashes, credentials or schema DDL.
            for query in ("SELECT password_hash FROM users", "SELECT * FROM webauthn_credentials",
                          "CREATE TABLE forbidden_spin_ddl (id int)"):
                denied = subprocess.run(["docker", "exec", "-e", f"PGPASSWORD={spin_password}", db_name,
                                         "psql", "-h", "127.0.0.1", "-U", "pdf_editor_spin", "-d", "pdf_editor",
                                         "-v", "ON_ERROR_STOP=1", "-c", query],
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                assert denied.returncode != 0, "Spin runtime unexpectedly has excess DB privileges"
            spin_url = f"postgres://pdf_editor_spin:{spin_password}@127.0.0.1:{db_port}/pdf_editor?connect_timeout=5&sslmode=disable"
            native_port, spin_port = port(), port()
            native_env = {**env, "DATABASE_URL": runtime_url, "RUN_MIGRATIONS": "false",
                          "APP_HOST": "127.0.0.1", "APP_PORT": str(native_port), "JWT_SECRET": jwt_secret,
                          "COOKIE_SECURE": "false", "WEBAUTHN_RP_ID": "localhost",
                          "WEBAUTHN_RP_ORIGIN": f"http://localhost:{native_port}", "EMAIL_DELIVERY_ENABLED": "false"}
            native, native_cold = launch([str(args.backend)], native_env, work / "native.log", native_port)
            spin_env = {**env, "SPIN_VARIABLE_DATABASE_URL": spin_url,
                        "SPIN_VARIABLE_DATABASE_HOST": f"127.0.0.1:{db_port}",
                        "SPIN_VARIABLE_JWT_SECRET": jwt_secret, "SPIN_VARIABLE_STARTED_AT_UNIX": str(int(time.time()))}
            (work / "spin-temp").mkdir()
            spin, spin_cold = launch([spin_binary, "up", "--from", str(ROOT / "spin.toml"),
                                      "--listen", f"127.0.0.1:{spin_port}", "--state-dir", str(work / "state"),
                                      "--temp", str(work / "spin-temp"), "--disable-cache",
                                      "--max-instance-memory", str(64 * 1024 * 1024)],
                                     spin_env, work / "spin.log", spin_port)
            ports = (native_port, spin_port)
            def sql(statement):
                return command(["docker", "exec", db_name, "psql", "-U", "pdf_editor", "-d", "pdf_editor",
                                "-v", "ON_ERROR_STOP=1", "-Atc", statement], capture=True).strip()
            health_contract(ports)
            access = identity_contract(ports, jwt_secret, sql)
            telemetry_contract(ports, jwt_secret, sql)
            timeout_contract(ports)
            results = {"spin_version": spin_version, "platform": platform.platform(),
                       "cpu": platform.processor() or pathlib.Path("/proc/cpuinfo").read_text().split("model name", 1)[-1].splitlines()[0].split(":", 1)[-1].strip(),
                       "rustc": command(["rustc", "--version"], capture=True).strip(),
                       "wasm_bytes": wasm.stat().st_size, "native_bytes": args.backend.stat().st_size}
            for name, process, p, cold in (("axum", native, native_port, native_cold), ("spin", spin, spin_port, spin_cold)):
                results[name] = {"cold_ready_ms": cold, "live": latency(p, "/health/live", {}),
                                 "me": latency(p, ME, bearer(access)), "rss_kib": rss_kib(process.pid)}
            args.benchmark.write_text(json.dumps(results, indent=2) + "\n")
            print(json.dumps(results, indent=2), flush=True)
            command(["docker", "stop", db_name], capture=True)
            paired(ports, "/health/live", 200)
            for _, _, body in paired(ports, "/health/ready", 503):
                assert json.loads(body)["status"] == "not_ready"
            paired(ports, ME, 500, headers=bearer(access))
            print("Database outage: liveness, readiness and authentication fail-closed passed", flush=True)
            spin_log = (work / "spin.log").read_text(errors="replace")
            assert '"request_id":"server-wasm-contract"' in spin_log
            for sensitive in (jwt_secret, spin_password, access):
                assert sensitive not in spin_log, "sensitive configuration or access token in Spin logs"
            print("Server-WASM contract tests passed", flush=True)
        except BaseException:
            for log in (work / "native.log", work / "spin.log"):
                if log.exists():
                    print(f"Last lines of {log.name}:\n" + "\n".join(log.read_text(errors="replace").splitlines()[-25:]), flush=True)
            raise
        finally:
            stop(spin)
            stop(native)
            subprocess.run(["docker", "rm", "-fv", db_name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


if __name__ == "__main__":
    main()
