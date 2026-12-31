# Runtime server-WASM · Spin

Prima etapă M4 oferă o componentă HTTP WASI Preview 2, testată cu Spin 4.4.0.
Interfața PDF și Web Worker-ul din browser continuă să execute operațiile PDF
local. Adaptorul nativ Axum rămâne runtime-ul de producție.

## Contracte portabile

`crates/backend-core` conține contractele pentru health, identitate, validarea
rapoartelor de telemetrie, cerințele JWT HS256 și politica rate limiting.
`apps/backend-spin` implementează adaptorul HTTP, variabilele de configurare,
PostgreSQL și colectarea metricilor pentru aceste rute:

| Rută | Metodă | Funcție |
| --- | --- | --- |
| `/health/live` | GET, HEAD | Liveness independent de DB |
| `/health/ready` | GET, HEAD | Verificare PostgreSQL și configurație |
| `/api/v1/auth/me` | GET, HEAD | Identitate și sesiune activă |
| `/api/v1/telemetry/pdf-operations` | POST | Telemetrie cu enumerații închise |
| `/metrics` | GET, HEAD | OpenMetrics pentru HTTP și operații PDF |

Identitatea folosește același `jsonwebtoken` pentru verificarea semnăturii și
a claim-urilor, aceeași configurație de issuer/audience și aceeași interogare
SQL cu sesiune activă, utilizator activ, expirare și versiune de token. Pe WASI,
furnizorul criptografic HS256 folosește RustCrypto HMAC prin interfața
`CryptoProvider`. Componenta verifică token-uri; emiterea și rotația rămân
în serviciul nativ. Legăturile criptografice native sunt absente din graful
de build al componentei WASI.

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
token-urilor, limitele de corp (inclusiv chunked), timeout-ul de citire,
cotele concurente, histogramele și indisponibilitatea PostgreSQL. Suita
produce și `target/server-wasm-benchmark.json`.

CI instalează binarul Spin 4.4.0 verificat cu SHA-256 din
[release-ul oficial](https://github.com/spinframework/spin/releases/tag/v4.4.0).
Build-ul aplicației folosește versiunea Spin SDK 5.2.0, fixată în Cargo.lock
și compatibilă cu WASI Preview 2. Scanarea dependențelor trece fără
vulnerabilități raportate; `cargo audit` semnalează `chrono`, dependență
tranzitivă a SDK-ului, ca unmaintained (RUSTSEC-2026-0543), pe lângă cele
două avertismente existente. Nu au fost adăugate excepții de audit.

## Rulare opțională

Pentru o instanță locală sau de staging, aplică
`infra/postgres/spin-role.sql` cu rolul de provisioning după migrații.
Rolul `pdf_editor_spin` are acces numai la coloanele necesare din
`users` și `sessions` și la operațiile de citire/inserare/actualizare din
`rate_limit_buckets`. Configurează login-ul și parola rolului prin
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
- `SPIN_VARIABLE_STARTED_AT_UNIX` — momentul lansării, pentru uptime.

După injectarea configurației:

```bash
export SPIN_VARIABLE_STARTED_AT_UNIX="$(date +%s)"
spin up --from spin.toml --listen 127.0.0.1:3000 \
  --state-dir target/spin-state --max-instance-memory 67108864
```

`/metrics` și health sunt endpoint-uri operaționale, pentru acces local
sau rețeaua de monitorizare. Manifestul nu expune rutele de înregistrare,
login, refresh, mutații cont, WebAuthn, S3, webhooks sau AI/RAG. Acestea
rămân în serviciul nativ, iar portarea lor va continua în verticale
separate. Nu există schimbări de rutare a traficului de producție.

## Benchmark local

Măsurarea folosește build-uri `--release`, procese
proaspete și cache-ul de compilare Wasmtime dezactivat, pe aceeași bază
PostgreSQL locală. Cold start înseamnă timpul de la lansare până la primul
răspuns readiness reușit. Pentru fiecare rută sunt 5 cereri de încălzire
și 100 cereri secvențiale pe conexiune HTTP persistentă de loopback.
RSS este memoria rezidentă agregată a procesului server și a descendenților
săi după măsurarea latențelor. Rezultatele sunt orientative pentru acest
hardware și această configurație, inclusiv overhead-ul hostului Spin și
agregarea metricilor.

Rulare locală din 31 decembrie 2026, AMD Ryzen 9 9955HX, Linux x86_64,
Rust 1.96.0, Spin 4.4.0, fără build-uri sau suite browser concurente.

| Metrică | Axum nativ | Spin WASI P2 |
| --- | ---: | ---: |
| Cold start până la readiness | 45.269 ms | 133.946 ms |
| Liveness p50 / p95 | 0.068 / 0.073 ms | 2.936 / 3.164 ms |
| Identitate p50 / p95 | 0.176 / 0.214 ms | 3.559 / 4.396 ms |
| RSS server + descendenți | 35.18 MiB | 147.71 MiB |
| Binar / componentă | 11 414 432 B | 529 766 B |

Dimensiunea componentei WASM exclude executabilul hostului Spin. Latența și
RSS includ overhead-ul hostului. Rezultatele susțin păstrarea Axum ca
referință de performanță în această etapă.
