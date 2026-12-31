#!/usr/bin/env python3
"""Contract tests and local benchmark for Axum and the real Spin WASI component."""
import argparse
import base64
import concurrent.futures
from contextlib import closing
import hashlib
import hmac
import http.client
from http.cookies import SimpleCookie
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
AUTH = "/api/v1/auth"
ME = AUTH + "/me"
REFRESH = AUTH + "/refresh"
LOGOUT = AUTH + "/logout"
PROFILE = AUTH + "/profile"
SESSIONS = AUTH + "/sessions"
REVOKE_OTHERS = SESSIONS + "/others/revoke"
SESSION_DAYS = 14
ACCESS_SECONDS = 600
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


def session_from_response(result, expected=200):
    status, headers, body = result
    assert status == expected, f"session response failed ({status}): {body[:200]!r}"
    assert headers["cache-control"] == "no-store, max-age=0"
    assert headers["pragma"] == "no-cache"
    jar = SimpleCookie()
    jar.load(headers["set-cookie"])
    cookie = jar["pdf_editor_session"]
    assert cookie["path"] == AUTH
    assert cookie["secure"] and cookie["httponly"] and cookie["samesite"].lower() == "strict"
    assert int(cookie["max-age"]) == SESSION_DAYS * 86400
    session = json.loads(body)
    assert session["expires_in"] == ACCESS_SECONDS and session["token_type"] == "Bearer"
    assert len(cookie.value) == 43 and len(session["csrf_token"]) == 43
    data = claims(session["access_token"])
    assert data["exp"] - data["iat"] == ACCESS_SECONDS
    session["cookie"] = f"pdf_editor_session={cookie.value}"
    return session


def register(native_port, name, password=None):
    return session_from_response(request(native_port, AUTH + "/register", method="POST",
        headers={"content-type": "application/json"},
        body=payload({"email": f"{uuid.uuid4()}@example.test", "display_name": name,
                      "password": password or secrets.token_hex(24)})), 201)


def login(native_port, email, password, agent):
    return session_from_response(request(native_port, AUTH + "/login", method="POST",
        headers={"content-type": "application/json", "user-agent": agent,
                 "x-forwarded-for": "192.0.2.42"},
        body=payload({"email": email, "password": password})))


def credentials(session):
    return {"cookie": session["cookie"], "x-csrf-token": session["csrf_token"]}


def sid(session):
    return str(uuid.UUID(claims(session["access_token"])["sid"]))


def uid(session):
    return str(uuid.UUID(session["user"]["id"]))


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
        if route.startswith(AUTH + "/"):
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


def lifecycle_contract(ports, secret, sql):
    native, spin = ports
    password = secrets.token_hex(24)
    actor = register(native, "Lifecycle Alice", password)
    stranger = register(native, "Lifecycle Bob")
    user_id = uid(actor)
    actor_id = sid(actor)
    auth = bearer(actor["access_token"])
    email = actor["user"]["email"]

    def list_sessions(session):
        results = paired(ports, SESSIONS, 200, headers=bearer(session["access_token"]))
        first, second = (json.loads(body)["sessions"] for _, _, body in results)
        assert first == second, "session rows, order and RFC3339 timestamps differ"
        assert first[0]["id"] == sid(session) and first[0]["current"]
        return first

    def audit(event):
        return int(sql(f"SELECT count(*) FROM audit_events WHERE user_id = '{user_id}' AND event_type = '{event}'"))

    def refresh(p, session):
        return request(p, REFRESH, method="POST", headers=credentials(session))

    # Session inventory is identical, and another tenant sees only its own.
    device = login(native, email, password, "Lifecycle browser")
    rows = list_sessions(actor)
    assert {row["id"] for row in rows} == {actor_id, sid(device)}
    assert rows[1]["user_agent"] == "Lifecycle browser"
    assert rows[1]["ip_address"] == "192.0.2.42"
    assert all(row["created_at"].endswith("Z") and row["expires_at"].endswith("Z") for row in rows)
    assert [row["id"] for row in list_sessions(stranger)] == [sid(stranger)]
    paired(ports, SESSIONS, 401)

    # Profile mutations are visible across adapters and audited once each.
    for p, label in ((spin, "  Updated in Spin  "), (native, "Updated in Axum")):
        result = request(p, PROFILE, method="PUT",
                         headers={**auth, "content-type": "application/json"},
                         body=payload({"display_name": label}))
        assert result[0] == 200 and json.loads(result[2])["user"]["display_name"] == label.strip()
        statuses = paired(ports, ME, 200, headers=auth)
        assert all(json.loads(body)["user"]["display_name"] == label.strip()
                   for _, _, body in statuses)
    assert audit("auth.profile_updated") == 2
    invalid_profile = {"content-type": "application/json"}
    paired(ports, PROFILE, 400, method="PUT", headers={**auth, **invalid_profile},
           body=payload({"display_name": "A"}))
    paired(ports, PROFILE, 401, method="PUT", headers=invalid_profile,
           body=payload({"display_name": "A"}))
    assert audit("auth.profile_updated") == 2

    # Incorrect CSRF and missing credentials leave the active session untouched.
    paired(ports, REFRESH, 401, method="POST")
    paired(ports, REFRESH, 403, method="POST", headers={"cookie": device["cookie"]})
    paired(ports, REFRESH, 403, method="POST",
           headers={**credentials(device), "x-csrf-token": "wrong"})
    paired(ports, LOGOUT, 403, method="POST",
           headers={**credentials(device), "x-csrf-token": "wrong"})
    paired(ports, ME, 200, headers=bearer(device["access_token"]))
    assert audit("auth.refresh") == 0

    # Force audit insertion to fail. Neither adapter may revoke the predecessor
    # or expose a successor if any write in the transaction fails.
    sql("""CREATE FUNCTION public.fixture_reject_refresh_audit() RETURNS trigger
          LANGUAGE plpgsql AS $$ BEGIN
          IF NEW.event_type = 'auth.refresh' THEN RAISE EXCEPTION 'fixture audit rejection'; END IF;
          RETURN NEW; END $$""")
    sql("""CREATE TRIGGER fixture_reject_refresh_audit BEFORE INSERT ON audit_events
          FOR EACH ROW EXECUTE FUNCTION public.fixture_reject_refresh_audit()""")
    try:
        paired(ports, REFRESH, 500, method="POST", headers=credentials(device))
        paired(ports, ME, 200, headers=bearer(device["access_token"]))
        assert audit("auth.refresh") == 0
        assert {row["id"] for row in list_sessions(actor)} == {actor_id, sid(device)}
    finally:
        sql("DROP TRIGGER fixture_reject_refresh_audit ON audit_events")
        sql("DROP FUNCTION public.fixture_reject_refresh_audit()")

    rotated = session_from_response(refresh(spin, device))
    assert sid(rotated) != sid(device) and rotated["cookie"] != device["cookie"]
    assert rotated["csrf_token"] != device["csrf_token"]
    paired(ports, ME, 200, headers=bearer(rotated["access_token"]))
    paired(ports, ME, 401, headers=bearer(device["access_token"]))
    paired(ports, REFRESH, 401, method="POST", headers=credentials(device))
    assert audit("auth.refresh") == 1
    # The fresh JWT signed inside WASI can be consumed and rotated by Axum.
    native_rotated = session_from_response(refresh(native, rotated))
    paired(ports, ME, 200, headers=bearer(native_rotated["access_token"]))
    paired(ports, ME, 401, headers=bearer(rotated["access_token"]))
    assert audit("auth.refresh") == 2

    # Race native and WASM refreshes of one cookie. Only one mutation commits.
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        race = list(pool.map(lambda p: refresh(p, native_rotated), ports))
    assert sorted(result[0] for result in race) == [200, 401], [r[0] for r in race]
    winner = session_from_response(next(result for result in race if result[0] == 200))
    assert audit("auth.refresh") == 3
    assert {row["id"] for row in list_sessions(actor)} == {actor_id, sid(winner)}
    paired(ports, ME, 401, headers=bearer(native_rotated["access_token"]))
    paired(ports, ME, 200, headers=bearer(winner["access_token"]))

    # All revocations are owner constrained, including an explicit invalid UUID.
    paired(ports, SESSIONS + "/invalid", 400, method="DELETE", headers=auth)
    paired(ports, SESSIONS + "/" + actor_id, 400, method="DELETE", headers=auth)
    paired(ports, SESSIONS + "/" + sid(stranger), 404, method="DELETE", headers=auth)
    paired(ports, SESSIONS + "/" + str(uuid.uuid4()), 404, method="DELETE", headers=auth)
    assert audit("auth.session_revoked") == 0
    assert request(spin, SESSIONS + "/" + sid(winner), method="DELETE", headers=auth)[0] == 204
    paired(ports, ME, 401, headers=bearer(winner["access_token"]))
    paired(ports, ME, 200, headers=bearer(stranger["access_token"]))
    assert audit("auth.session_revoked") == 1

    # Logout of a valid session issues an expiring cookie and invalidates JWTs in both adapters.
    logout_device = login(native, email, password, "Logout device")
    status, headers, body = request(spin, LOGOUT, method="POST", headers=credentials(logout_device))
    assert status == 204 and not body
    removed = SimpleCookie()
    removed.load(headers["set-cookie"])
    cookie = removed["pdf_editor_session"]
    assert cookie["max-age"] == "0" and cookie["path"] == AUTH
    assert cookie["secure"] and cookie["httponly"] and cookie["samesite"].lower() == "strict"
    paired(ports, ME, 401, headers=bearer(logout_device["access_token"]))
    paired(ports, LOGOUT, 403, method="POST", headers=credentials(logout_device))
    assert audit("auth.logout") == 1

    # Logout and refresh acquire the same account-first lock. Depending on
    # which consumes the original cookie, only the matching transition wins.
    race_device = login(native, email, password, "Logout rotation race")
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        rotating = pool.submit(refresh, spin, race_device)
        logging_out = pool.submit(request, native, LOGOUT, method="POST", headers=credentials(race_device))
        rotated_race, logged_out_race = rotating.result(), logging_out.result()
    assert (rotated_race[0], logged_out_race[0]) in ((200, 403), (401, 204))
    paired(ports, ME, 401, headers=bearer(race_device["access_token"]))
    if rotated_race[0] == 200:
        race_successor = session_from_response(rotated_race)
        paired(ports, ME, 200, headers=bearer(race_successor["access_token"]))

    # Refresh must reject an expired cookie, independently of access JWT age.
    expired_device = login(native, email, password, "Expired device")
    sql(f"UPDATE sessions SET created_at=now()-interval '2 days', idle_expires_at=now()-interval '1 day' WHERE id='{sid(expired_device)}'")
    paired(ports, REFRESH, 401, method="POST", headers=credentials(expired_device))

    # The refresh rate bucket is shared, scoped by the opaque cookie itself.
    limited_device = login(native, email, password, "Rate limited device")
    if int(time.time()) % 60 >= 54:
        time.sleep(61 - int(time.time()) % 60)
    start = int(time.time()) // 60 * 60
    opaque = limited_device["cookie"].split("=", 1)[1]
    digest = hmac.new(secret.encode(), b"pdf-editor-rate-limit-v1\0refresh_session\0" + opaque.encode(), hashlib.sha256).hexdigest()
    sql(f"INSERT INTO rate_limit_buckets (scope_hash, category, window_start, request_count, expires_at) VALUES (decode('{digest}','hex'), 'refresh_session', to_timestamp({start}), 59, to_timestamp({start + 120}))")
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        limited_race = list(pool.map(lambda p: refresh(p, limited_device), ports))
    assert sorted(result[0] for result in limited_race) == [200, 429]
    limited_successor = session_from_response(next(result for result in limited_race if result[0] == 200))
    limited_response = next(result for result in limited_race if result[0] == 429)
    assert int(limited_response[1]["retry-after"]) > 0
    assert json.loads(limited_response[2])["error"]["code"] == "rate_limited"

    # Start revocation while rotation deliberately holds the account lock with
    # a newly inserted, uncommitted successor. The later statement must observe
    # the fresh snapshot after the lock is released and revoke that successor.
    concurrent_device = login(native, email, password, "Concurrent rotation")
    sql("""CREATE FUNCTION public.fixture_hold_refresh_audit() RETURNS trigger
          LANGUAGE plpgsql AS $$ BEGIN
          IF NEW.event_type = 'auth.refresh' THEN PERFORM pg_sleep(1); END IF;
          RETURN NEW; END $$""")
    sql("""CREATE TRIGGER fixture_hold_refresh_audit BEFORE INSERT ON audit_events
          FOR EACH ROW EXECUTE FUNCTION public.fixture_hold_refresh_audit()""")
    try:
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            rotation = pool.submit(refresh, native, concurrent_device)
            for _ in range(40):
                if sql("SELECT count(*) FROM pg_stat_activity WHERE wait_event='PgSleep' AND query LIKE '%auth_rotate_session%'") == "1":
                    break
                time.sleep(0.02)
            else:
                raise AssertionError("rotation did not reach the locked audit fixture")
            revocation = pool.submit(request, spin, REVOKE_OTHERS, method="POST", headers=auth)
            rotated_result, revoked_result = rotation.result(), revocation.result()
        assert rotated_result[0] == 200 and revoked_result[0] == 204
        successor = session_from_response(rotated_result)
        paired(ports, ME, 401, headers=bearer(successor["access_token"]))
        paired(ports, ME, 401, headers=bearer(limited_successor["access_token"]))
    finally:
        sql("DROP TRIGGER fixture_hold_refresh_audit ON audit_events")
        sql("DROP FUNCTION public.fixture_hold_refresh_audit()")
    paired(ports, ME, 401, headers=bearer(concurrent_device["access_token"]))
    assert [row["id"] for row in list_sessions(actor)] == [actor_id]
    assert audit("auth.other_sessions_revoked") == 1
    # Axum uses the same atomic revocation path, including an empty device set.
    assert request(native, REVOKE_OTHERS, method="POST", headers=auth)[0] == 204
    assert audit("auth.other_sessions_revoked") == 2
    for p in ports:
        status, _, body = request(p, "/metrics")
        assert status == 200 and actor_id.encode() not in body and sid(winner).encode() not in body
    assert metric(request(spin, "/metrics")[2], "pdf_editor_http_requests_total",
                  {"method": "DELETE", "route": SESSIONS + "/{session_id}", "status": "204"}) == 1

    # No raw session or access tokens may be persisted in audit events.
    assert sql(f"SELECT count(*) FROM audit_events WHERE user_id = '{user_id}' AND metadata <> '{{}}'::jsonb") == "0"
    print("Session lifecycle: cookies and CSRF, native/Spin JWT rotation, audit rollback, session inventory, tenant-scoped revocation, logout and rotation race passed", flush=True)
    return actor["access_token"], [rotated["cookie"].split("=", 1)[1], rotated["csrf_token"], winner["access_token"]]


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
                          "CREATE TABLE forbidden_spin_ddl (id int)",
                          "UPDATE users SET token_version=99", "DELETE FROM sessions",
                          "SELECT * FROM audit_events"):
                denied = subprocess.run(["docker", "exec", "-e", f"PGPASSWORD={spin_password}", db_name,
                                         "psql", "-h", "127.0.0.1", "-U", "pdf_editor_spin", "-d", "pdf_editor",
                                         "-v", "ON_ERROR_STOP=1", "-c", query],
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                assert denied.returncode != 0, "Spin runtime unexpectedly has excess DB privileges"
            spin_url = f"postgres://pdf_editor_spin:{spin_password}@127.0.0.1:{db_port}/pdf_editor?connect_timeout=5&sslmode=disable"
            native_port, spin_port = port(), port()
            native_env = {**env, "DATABASE_URL": runtime_url, "RUN_MIGRATIONS": "false",
                          "APP_HOST": "127.0.0.1", "APP_PORT": str(native_port), "JWT_SECRET": jwt_secret,
                          "COOKIE_SECURE": "true", "ACCESS_TOKEN_SECONDS": str(ACCESS_SECONDS),
                          "SESSION_DAYS": str(SESSION_DAYS), "WEBAUTHN_RP_ID": "localhost",
                          "WEBAUTHN_RP_ORIGIN": f"http://localhost:{native_port}", "EMAIL_DELIVERY_ENABLED": "false"}
            native, native_cold = launch([str(args.backend)], native_env, work / "native.log", native_port)
            spin_env = {**env, "SPIN_VARIABLE_DATABASE_URL": spin_url,
                        "SPIN_VARIABLE_DATABASE_HOST": f"127.0.0.1:{db_port}",
                        "SPIN_VARIABLE_JWT_SECRET": jwt_secret, "SPIN_VARIABLE_STARTED_AT_UNIX": str(int(time.time())),
                        "SPIN_VARIABLE_ACCESS_TOKEN_SECONDS": str(ACCESS_SECONDS), "SPIN_VARIABLE_SESSION_DAYS": str(SESSION_DAYS)}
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
            lifecycle_access, lifecycle_secrets = lifecycle_contract(ports, jwt_secret, sql)
            telemetry_contract(ports, jwt_secret, sql)
            timeout_contract(ports)
            results = {"spin_version": spin_version, "platform": platform.platform(),
                       "cpu": platform.processor() or pathlib.Path("/proc/cpuinfo").read_text().split("model name", 1)[-1].splitlines()[0].split(":", 1)[-1].strip(),
                       "rustc": command(["rustc", "--version"], capture=True).strip(),
                       "wasm_bytes": wasm.stat().st_size, "native_bytes": args.backend.stat().st_size}
            for name, process, p, cold in (("axum", native, native_port, native_cold), ("spin", spin, spin_port, spin_cold)):
                results[name] = {"cold_ready_ms": cold, "live": latency(p, "/health/live", {}),
                                 "me": latency(p, ME, bearer(access)),
                                 "sessions": latency(p, SESSIONS, bearer(lifecycle_access)), "rss_kib": rss_kib(process.pid)}
            args.benchmark.write_text(json.dumps(results, indent=2) + "\n")
            print(json.dumps(results, indent=2), flush=True)
            command(["docker", "stop", db_name], capture=True)
            paired(ports, "/health/live", 200)
            for _, _, body in paired(ports, "/health/ready", 503):
                assert json.loads(body)["status"] == "not_ready"
            paired(ports, ME, 500, headers=bearer(access))
            paired(ports, SESSIONS, 500, headers=bearer(lifecycle_access))
            print("Database outage: liveness, readiness and authentication fail-closed passed", flush=True)
            spin_log = (work / "spin.log").read_text(errors="replace")
            assert '"request_id":"server-wasm-contract"' in spin_log
            for sensitive in (jwt_secret, spin_password, access, lifecycle_access, *lifecycle_secrets):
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
