# Runtime server-WASM · Spin

Verticalele M4.1 și M4.2 oferă o componentă HTTP WASI Preview 2, testată cu Spin 4.4.0.
Interfața PDF și Web Worker-ul din browser continuă să execute operațiile PDF
local. Adaptorul nativ Axum rămâne runtime-ul de producție.

## Contracte portabile

`crates/backend-core` conține contractele pentru health, identitate, validarea
rapoartelor de telemetrie, JWT HS256, emiterea credențialelor de sesiune,
politica cookie/CSRF și rate limiting.
`apps/backend-spin` implementează adaptorul HTTP, variabilele de configurare,
PostgreSQL și colectarea metricilor pentru aceste rute:

| Rută | Metodă | Funcție |
| --- | --- | --- |
| `/health/live` | GET, HEAD | Liveness independent de DB |
| `/health/ready` | GET, HEAD | Verificare PostgreSQL și configurație |
| `/api/v1/auth/me` | GET, HEAD | Identitate și sesiune activă |
| `/api/v1/auth/refresh` | POST | Rotație single-use și JWT nou |
| `/api/v1/auth/logout` | POST | Revocare cu CSRF și expirarea cookie-ului |
| `/api/v1/auth/profile` | PUT | Actualizarea numelui public |
| `/api/v1/auth/sessions` | GET, HEAD | Inventarul sesiunilor active |
| `/api/v1/auth/sessions/{session_id}` | DELETE | Revocarea unui alt dispozitiv |
| `/api/v1/auth/sessions/others/revoke` | POST | Revocarea tuturor celorlalte sesiuni |
| `/api/v1/telemetry/pdf-operations` | POST | Telemetrie cu enumerații închise |
| `/metrics` | GET, HEAD | OpenMetrics pentru HTTP și operații PDF |

Identitatea folosește același `jsonwebtoken` pentru verificarea semnăturii și
a claim-urilor, aceeași configurație de issuer/audience și aceeași interogare
SQL cu sesiune activă, utilizator activ, expirare și versiune de token. Pe WASI,
furnizorul criptografic HS256 folosește RustCrypto HMAC prin interfața
`CryptoProvider`. Ambele adaptoare emit JWT-uri HS256 cu aceeași structură
de claim-uri și aceleași durate, astfel încât o sesiune inițiată în Axum poate
fi rotită în Spin și invers. Credențialele opace sunt generate din 32 de
octeți aleatori, iar SHA-256 și comparația CSRF constant-time la refresh sunt comune.
Legăturile criptografice native sunt absente din graful de build al componentei WASI.

Migrarea `202607140010_session_lifecycle.sql` definește funcțiile comune
pentru refresh, logout, revocarea sesiunilor și profil. Ele rulează cu
privilegiile apelantului (`SECURITY INVOKER`), în aceeași tranzacție ca
interogarea, și persistă evenimentul de audit împreună cu mutația. Operațiile
autentificate blochează mai întâi utilizatorul și apoi sesiunea actorului;
rotația verifică din nou statusul, versiunea, expirarea și digesturile
cookie/CSRF. În READ COMMITTED, comenzile succesive din funcțiile VOLATILE
văd starea confirmată după eliberarea lock-ului. Așa, revocarea tuturor
celorlalte sesiuni include și succesorul unui refresh concurent care a
terminat primul. Un eșec de audit anulează mutația. Referințe PostgreSQL
pentru [lock-uri pe rânduri](https://www.postgresql.org/docs/17/explicit-locking.html)
și [semantica funcțiilor VOLATILE](https://www.postgresql.org/docs/current/xfunc-volatility.html).

Rapoartele de telemetrie folosesc aceleași limite și categorii. Rate limiting
este comun celor două runtime-uri: aceeași derivare HMAC a scope-ului, aceeași
fereastră și aceeași interogare atomică în PostgreSQL. Mentenanța existentă
continuă să curețe contoarele expirate.

Spin instanțiază componentele WASI P2 la fiecare cerere. Metricile pentru
rutele portate sunt agregate atomic în SQLite, prin capabilitatea de stocare
a hostului Spin, și sunt exportate cu numele, label-urile și limitele de
histogramă ale metricilor Axum. Contoarele persistă între invocări. Sunt
incluse doar familiile HTTP și operații PDF ale acestei verticale; metricile
integrărilor native sunt oferite în continuare de Axum.

Logurile JSON includ request ID, metodă, rută canonică, status și durată.
Metodele HTTP necunoscute sunt grupate sub label-ul `OTHER`, iar rutele
necunoscute sub `unmatched`. Corpul cererii de telemetrie este citit în flux,
cu limită de 1 MiB și deadline de 30 de secunde. Pentru PostgreSQL, capabilitatea
sincronă P2 se bazează pe timeout-ul de conectare configurat și timeout-ul de
statement al rolului dedicat (25 s). Un apel sincron în host nu poate fi
întrerupt direct de timerul asincron din guest, astfel că paritatea unui
deadline strict end-to-end rămâne un criteriu pentru integrarea completă.

Referințe Spin pentru [HTTP și ciclul componentelor WASI](https://spinframework.dev/v4/http-trigger),
[capabilitățile PostgreSQL](https://spinframework.dev/v4/rdbms-storage) și
[configurarea secretelor și SQLite](https://spinframework.dev/v4/dynamic-configuration).

## Build și verificare locală

Pe Linux x86_64, cu Rust 1.96, Docker, Python 3 și Spin 4.4.0:

```bash
rustup target add wasm32-wasip2
cargo build --package backend --release --locked
cargo build --package backend-spin --target wasm32-wasip2 --release --locked
scripts/test-server-wasm.py --spin spin
```

Suita pornește un PostgreSQL izolat, aplică migrațiile, creează două roluri
cu privilegii distincte și rulează aceleași cereri în cele două adaptoare.
Ea verifică token-uri reale emise de nativ, semnături/algoritmi/claim-uri,
separarea utilizatorilor, expirarea și revocarea sesiunilor, versionarea
token-urilor, atributele cookie-urilor, CSRF, profilul, inventarul sesiunilor,
JWT-uri semnate și rotite în ambele runtime-uri, rollback de audit injectat,
refresh single-use concurent și revocare globală în timpul unei rotații.
Verifică și limitele de corp (inclusiv chunked), timeout-ul de citire,
cotele concurente, histogramele și indisponibilitatea PostgreSQL. Suita
produce și `target/server-wasm-benchmark.json`.

CI instalează binarul Spin 4.4.0 verificat cu SHA-256 din
[release-ul oficial](https://github.com/spinframework/spin/releases/tag/v4.4.0).
Build-ul aplicației folosește versiunea Spin SDK 5.2.0, fixată în Cargo.lock
și compatibilă cu WASI Preview 2. Scanarea dependențelor trece fără
vulnerabilități raportate; `cargo audit` semnalează `chrono`, dependență
tranzitivă a SDK-ului, ca unmaintained (RUSTSEC-2026-0543), pe lângă cele
două avertismente existente. M4.2 reutilizează pachetele existente din Cargo.lock. Nu au fost adăugate
excepții de audit.

## Rulare opțională

Pentru o instanță locală sau de staging, aplică
`infra/postgres/spin-role.sql` cu rolul de provisioning după migrații.
După upgrade la M4.2, reaplică scriptul de rol pentru granturile noi.
Rolul `pdf_editor_spin` poate citi coloanele de profil, starea
utilizatorului, metadatele sesiunilor și digesturile SHA-256 ale tokenurilor.
Poate actualiza numele public, insera sesiuni, modifica doar data revocării,
insera evenimente de audit și opera asupra contoarelor de rate limiting.
Accesul la hash-urile de parole, credențialele WebAuthn, modificarea
versiunii tokenurilor, ștergerea sesiunilor și DDL sunt respinse în testele
de privilegii. Configurează login-ul și parola rolului prin
mecanismul existent de administrare a secretelor. Folosește o bază izolată
pentru experimente. De exemplu, cu URL-ul de provisioning al acelei baze:

```bash
psql "$MIGRATOR_DATABASE_URL" -v ON_ERROR_STOP=1 -f infra/postgres/spin-role.sql
psql "$MIGRATOR_DATABASE_URL" -c 'ALTER ROLE pdf_editor_spin LOGIN'
psql "$MIGRATOR_DATABASE_URL" -c '\password pdf_editor_spin'
```

Manifestul `spin.toml` declară explicit hostul PostgreSQL accesibil,
secretele necesare și store-ul SQLite local. În staging, păstrează accesul printr-un proxy de încredere
care setează `X-Forwarded-For` și limitele de cerere. Configurează prin providerul
de variabile Spin:

- `SPIN_VARIABLE_DATABASE_URL` — URL PostgreSQL pentru rolul dedicat, cu
  `connect_timeout=5` și politica TLS a mediului;
- `SPIN_VARIABLE_DATABASE_HOST` — host și port (de exemplu
  `127.0.0.1:5432`), limita exactă a accesului outbound;
- `SPIN_VARIABLE_JWT_SECRET` — secretul JWT al aceluiași mediu;
- `SPIN_VARIABLE_JWT_ISSUER` și `SPIN_VARIABLE_JWT_AUDIENCE` — valorile
  folosite de nativ dacă diferă de valorile implicite din manifest;
- `SPIN_VARIABLE_ACCESS_TOKEN_SECONDS` și `SPIN_VARIABLE_SESSION_DAYS` —
  aceleași durate ca în Axum (implicit 900 secunde și 30 de zile);
- `SPIN_VARIABLE_COOKIE_SECURE` — implicit `true`, conform politicii
  mediului nativ; activează pentru staging cu HTTPS;
- `SPIN_VARIABLE_STARTED_AT_UNIX` — momentul lansării, pentru uptime.

După injectarea configurației:

```bash
export SPIN_VARIABLE_STARTED_AT_UNIX="$(date +%s)"
spin up --from spin.toml --listen 127.0.0.1:3000 \
  --state-dir target/spin-state --max-instance-memory 67108864
```

`/metrics` și health sunt endpoint-uri operaționale, pentru acces local
sau rețeaua de monitorizare. Înregistrarea, login-ul cu parolă, schimbarea sau recuperarea parolei,
verificarea emailului, ștergerea contului, WebAuthn, S3, webhooks și AI/RAG
folosesc în continuare serviciul nativ și constituie verticalele următoare.
Activarea adaptorului de sesiuni se face pentru mediul local/staging, cu
aceleași secrete JWT, issuer/audience și durate de sesiune ca în Axum.

## Benchmark local

Măsurarea folosește build-uri `--release`, procese
proaspete și cache-ul de compilare Wasmtime dezactivat, pe aceeași bază
PostgreSQL locală. Cold start înseamnă timpul de la lansare până la primul
răspuns readiness reușit. Pentru fiecare rută (health, identitate, inventar sesiuni) sunt 5 cereri de încălzire
și 100 cereri secvențiale pe conexiune HTTP persistentă de loopback.
RSS este memoria rezidentă agregată a procesului server și a descendenților
săi după măsurarea latențelor. Rezultatele sunt orientative pentru acest
hardware și această configurație, inclusiv overhead-ul hostului Spin și
agregarea metricilor.

Rulare locală M4.2 din 31 decembrie 2026, AMD Ryzen 9 9955HX, Linux x86_64,
Rust 1.96.0, Spin 4.4.0, fără build-uri sau suite browser concurente.

| Metrică | Axum nativ | Spin WASI P2 |
| --- | ---: | ---: |
| Cold start până la readiness | 63.928 ms | 158.883 ms |
| Liveness p50 / p95 | 0.077 / 0.098 ms | 2.913 / 3.228 ms |
| Identitate p50 / p95 | 0.176 / 0.223 ms | 3.598 / 4.571 ms |
| Inventar sesiuni p50 / p95 | 0.234 / 0.460 ms | 3.869 / 4.339 ms |
| RSS server + descendenți | 35.85 MiB | 167.12 MiB |
| Binar / componentă | 11 422 184 B | 680 938 B |

Dimensiunea componentei WASM exclude executabilul hostului Spin. Latența și
RSS includ overhead-ul hostului. Rezultatele susțin păstrarea Axum ca
referință de performanță în această etapă.
