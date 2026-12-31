# PDF Editor · Rust/WASM

Editor PDF local-first construit ca workspace Rust. Documentele sunt procesate
în browser, într-un Web Worker WebAssembly persistent, iar backend-ul primește
telemetrie operațională și cereri de cont. PDF-urile rezultate pot fi salvate
explicit în istoricul privat opțional, configurabil cu R2/S3. Asistentul AI
opțional trimite fragmente de text numai după confirmarea fiecărei cereri.
Indexul privat RAG permite căutarea și citarea documentelor salvate, cu
acord separat pentru indexarea textului extras local.
Verticalele livrate implementează 27 de
instrumente PDF (Merge, Split, Compress, Delete Pages, Imagini → PDF, PDF →
Imagini PNG, Page Numbers, Metadata, Rotate, Reorder, Crop, Watermark Unicode,
Adnotează vectorial, Completează formulare AcroForm, Conversie/Validare
PDF/A-2b, Comparare vizuală, N-Up, Semne de carte, OCR română/engleză, Extract Text, Extract Images, Redact real, Protejează AES-256,
Deblochează, Semnare PKCS#7, Verificare semnături X.509, Flatten) plus Inspect
live, randare vizuală `hayro`, previzualizare PDF rezultat și arhivare ZIP, de
la interfață până la motorul PDF și observabilitate.

> Aceasta este fundația noii arhitecturi, nu încă paritatea funcțională 1:1 cu
> aplicația originală. Starea exactă și următoarele milestone-uri sunt în
> [roadmap](docs/roadmap.md).

## Ce este funcțional

- adaptor experimental server-WASM cu Spin/WASI Preview 2, contracte Rust
  comune pentru health, identitate, telemetrie, rotație și revocare sesiuni,
  profil, PostgreSQL cu rol dedicat, rate limiting partajat și OpenMetrics. Vezi [runtime server-WASM](docs/server-wasm.md).

- index privat RAG opțional, cu extracție locală în Web Worker, căutare
  PostgreSQL per cont, transfer selectiv și răspunsuri cu citări validate.
  Vezi [contractul și configurarea RAG](docs/private-rag.md).

- asistent AI opțional pentru chat cu textul selectat, rezumare și reformulare,
  cu adaptor OpenAI Responses, confirmare per cerere, cote, idempotency și
  circuit breaker. Vezi [contractul AI](docs/ai-provider.md).

- webhook-uri opționale semnate pentru evenimentele istoricului privat, cu
  HMAC-SHA256, outbox tranzacțional, retry și protecție SSRF. Configurarea și
  contractul receptorului sunt în [documentația webhook](docs/signed-webhooks.md).

- istoric privat opțional în R2/S3, pentru conturi cu email verificat, cu
  activare explicită, salvare per rezultat, cote, retenție și ștergere verificată.
  Configurarea și modelul de securitate sunt descrise în
  [documentația de stocare](docs/private-storage.md);

- UI Yew compilat în WASM, cu drag & drop, coadă de fișiere, thumbnail-uri și
  previzualizări reale de pagină randate cu `hayro` (compatibile CSP
  `style-src 'self'`), overlay-uri interactive drag-to-draw pentru CropBox,
  Watermark, Redact, ștampilă de semnătură și adnotare vectorială (text,
  highlight, dreptunghi, desen/semnătură la mână liberă), inspector și formular
  interactiv AcroForm, previzualizare live pagină cu pagină a PDF-ului rezultat
  înainte de descărcare, înlănțuire directă în memorie a rezultatului (output
  chaining cu un click), arhivare `.zip` 1-click, inspector live cu detectare
  automată a PDF-urilor criptate și rute dedicate pentru toate cele 27 de
  instrumente;
- Merge, Split, Compress (cu curățare opțională de metadate), Delete Pages,
  Imagini JPEG/PNG → PDF (fără recodare JPEG și cu `/SMask` pentru PNG RGBA),
  PDF → Imagini PNG (randare CPU în Rust pur `hayro` până la 300 DPI), Page
  Numbers Unicode, Metadata Editor UTF-16BE, Rotate, Reorder, Crop, Watermark
  Unicode cu font TrueType subset embedded, Adnotare vectorială (text Unicode,
  highlight `/BM /Multiply`, dreptunghi, freehand), Inspect & Fill AcroForm
  (text, checkbox, choice, regenerare `/AP /N` Unicode + flatten opțional),
  Conversie și validare ISO 19005-2 PDF/A-2b (sRGB ICC `GTS_PDFA1`, XMP
  sincronizat, substituire Base-14, LZW → Flate, eliminare JS/acțiuni active),
  Comparare vizuală PDF (raport pe pagină și PNG de diferențe), N-Up vectorial
  (grilă, format, margini și spațiere), semne de carte Unicode ierarhice,
  OCR local în română și engleză (Tesseract WASM, export UTF-8 și strat text
  invizibil opțional), Extract Text, Extract Images (JPEG lossless + PNG cu `/SMask`), Redact real
  cu eliminarea operatorilor de text/imagini/adnotări, criptare AES-256
  (ISO 32000-2 V5/R6), decriptare RC4/AES-128/AES-256, semnare PKCS#7 detached
  (ECDSA P-256 și RSA, update incremental + ștampilă vizuală Unicode),
  verificare semnături + lanț X.509, arhivare PKZIP, Flatten (inclusiv
  appearance matrices complexe) și Inspect implementate în Rust;
- Web Worker WASM persistent și pre-încălzit, cu transfer zero-copy de
  `ArrayBuffer` între UI și worker, fără copierea documentelor în memoria WASM a
  interfeței și fără upload de conținut PDF;
- protocol worker versionat, cu request ID și erori stabile, testat automat;
- SEO complet: `robots.txt` și `sitemap.xml` generate sigur în NGINX, meta
  Open Graph / Twitter, date structurate JSON-LD (`WebApplication`, `FAQPage`),
  `manifest.webmanifest`, favicon SVG și imagine social preview self-hosted;
- backend Axum cu health checks, request IDs, loguri JSON și OpenMetrics;
- PostgreSQL 18 cu pool `sqlx`, migrații embedded și readiness dependent de DB;
- conturi cu parole Argon2id, sesiuni server-side rotative, JWT-uri scurte și
  protecție CSRF pentru operațiile bazate pe cookie;
- rate limiting distribuit pentru autentificare, cu bucket-uri PostgreSQL,
  scope-uri HMAC și răspuns standard `429 Retry-After`;
- telemetrie pentru succes, eroare și durata procesării client-side;
- NGINX, Prometheus LTS, Loki, Grafana Alloy și dashboard Grafana preconfigurat;
- imagini multi-stage, procese non-root și containere read-only unde este
  posibil;
- CI pentru format, Clippy, teste native (`pdf-engine`, `pdf-worker`,
  `frontend`, `backend`), ținte WASM, configurații, CSP renderer, smoke tests
  pe containerul frontend (SEO, CSP, MIME WASM), teste browser E2E cu
  WebAuthn real și PostgreSQL izolat, plus scanare imagini;
- CD către GitHub Container Registry și rollout VPS atomic prin SSH, cu host
  key pinning, backup pre-deploy, health-check și rollback automat;
- backup-uri PostgreSQL criptate în flux cu `age`, upload R2/S3 și verificare
  prin restaurare completă într-o bază temporară.

## Arhitectură

```text
Fișiere locale
    │
    ▼
Yew UI ── transferable buffers ──► Web Worker
    │                                  │
    │ numai metadate                   ▼
    │ operație/status/durată       pdf-engine + lopdf
    ▼                                  │
NGINX ──► Axum                         └──► Blob URL / download local
            ├── PostgreSQL
            ├── JSON logs ──► Alloy ──► Loki
            └── /metrics ────────────────► Prometheus
                                                │
                                                ▼
                                             Grafana
```

Conținutul documentelor tranzitorii nu traversează limita de rețea. Persistența
R2/S3 va fi disponibilă numai pentru un flux explicit de istoric și va necesita
consimțământ, autorizare și politici de retenție. Mai multe detalii sunt în
[deciziile de arhitectură](docs/architecture.md).

## Pornire rapidă

Cerința minimă este Docker cu pluginul Compose.

```bash
cp .env.example .env
docker compose up --build -d
docker compose ps
```

Aplicația este disponibilă la <http://localhost:8080>, iar Grafana la
<http://localhost:3000>. Schimbă `GRAFANA_ADMIN_PASSWORD` în `.env` înaintea
oricărui deployment accesibil din rețea. Schimbă obligatoriu și
`POSTGRES_PASSWORD`; valorile implicite sunt destinate exclusiv dezvoltării.

Verificări rapide:

```bash
curl --fail http://localhost:8080/health/ready
curl --fail http://localhost:8080/health/live
docker compose logs --tail=100 backend frontend
```

Porturile pot fi mutate fără modificarea fișierelor:

```bash
HTTP_PORT=18080 GRAFANA_PORT=13000 docker compose up --build -d
```

Oprire:

```bash
docker compose down
```

Deployment-ul public nu trebuie pornit numai din configurația locală de mai
sus. Override-ul de producție adaugă TLS automat, secrets montate din fișiere,
migrare one-shot și elimină expunerea directă a frontend-ului/Grafana. Pașii
compleți sunt în [ghidul de deployment VPS](docs/deployment.md).
Procedura de backup, testul de restaurare și pașii de disaster recovery sunt în
[runbook-ul dedicat](docs/disaster-recovery.md).

Adaugă `--volumes` numai dacă vrei să ștergi și baza PostgreSQL, plus istoricul
local Prometheus, Loki și Grafana.

## Dezvoltare și verificare

Versiunea Rust și ținta WASM sunt fixate în `rust-toolchain.toml`.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo check -p pdf-worker --target wasm32-unknown-unknown --release --locked
cargo check -p frontend --target wasm32-unknown-unknown --release --locked
```

Motorul PDF este independent de browser; testele native construiesc documente
de probă și verifică numărul, ordinea și textul paginilor după Merge/Split.
Build-ul de producție al frontend-ului instalează versiunile fixate de
`wasm-pack` și Trunk în [Dockerfile](docker/frontend/Dockerfile).

Testele E2E rulează frontend-ul și backend-ul din imagini Docker, cu PostgreSQL
temporar, migrații separate și rol de runtime cu privilegii limitate. Sunt
necesare Node.js 22+, Chrome (`BROWSER_BIN` permite selectarea executabilului),
Docker Compose, jq, curl, qpdf, Poppler și fontul DejaVu Sans pentru fixture-ul OCR.

```bash
docker build -f docker/frontend/Dockerfile -t wasm-pdf-frontend:ci .
docker build -f docker/backend/Dockerfile -t wasm-pdf-backend:ci .
scripts/test-browser-e2e.sh
```

Suita verifică procesarea PDF în WASM, descărcările PNG/ZIP, N-Up, semnele de
carte Unicode și telemetria fără upload de documente. Folosește authenticatorul
virtual din [Chrome DevTools Protocol](https://chromedevtools.github.io/devtools-protocol/tot/WebAuthn/)
pentru înregistrarea și autentificarea prin passkey, împreună cu teste API
negative pentru autorizare, CSRF, replay, coduri de backup, revocarea
sesiunilor și rate limiting. Conturile și secretele de test sunt generate
la fiecare rulare, iar containerele, volumele și profilul Chrome sunt temporare.
Suita rulează și în jobul CI `Build frontend image`.

## API backend

| Metodă | Rută | Scop |
| --- | --- | --- |
| `GET` | `/health/live` | liveness fără dependențe externe |
| `GET` | `/health/ready` | readiness și uptime |
| `GET` | `/metrics` | OpenMetrics, accesibil intern Prometheus |
| `POST` | `/api/v1/auth/register` | creare cont și sesiune inițială |
| `POST` | `/api/v1/auth/login` | autentificare și sesiune nouă |
| `POST` | `/api/v1/auth/refresh` | rotație sesiune; necesită cookie și `X-CSRF-Token` |
| `POST` | `/api/v1/auth/logout` | revocare sesiune; necesită cookie și `X-CSRF-Token` |
| `GET` | `/api/v1/auth/me` | identitatea asociată unui JWT Bearer activ |
| `PUT` | `/api/v1/auth/profile` | actualizare nume public |
| `PUT` | `/api/v1/auth/password` | schimbare parolă, revocare globală și sesiune nouă |
| `DELETE` | `/api/v1/auth/account` | ștergere permanentă după reconfirmarea parolei |
| `GET` | `/api/v1/auth/sessions` | dispozitive/sesiuni active, cu IP și expirare |
| `DELETE` | `/api/v1/auth/sessions/{id}` | revocarea unei alte sesiuni |
| `POST` | `/api/v1/auth/sessions/others/revoke` | revocarea tuturor celorlalte sesiuni |
| `POST` | `/api/v1/auth/passkeys/register/start` | challenge de înrolare, cu JWT și reconfirmarea parolei |
| `POST` | `/api/v1/auth/passkeys/register/finish` | verificare attestation și salvare passkey |
| `POST` | `/api/v1/auth/passkeys/login/finish` | verificare assertion și emitere sesiune MFA |
| `GET` | `/api/v1/auth/passkeys` | passkeys și numărul codurilor de backup rămase |
| `DELETE` | `/api/v1/auth/passkeys/{id}` | eliminare passkey după reconfirmarea parolei |
| `POST` | `/api/v1/auth/mfa/disable` | eliminarea tuturor factorilor după reconfirmarea parolei |
| `POST` | `/api/v1/auth/mfa/backup-code` | consumă un cod one-time după etapa de parolă |
| `POST` | `/api/v1/auth/mfa/backup-codes/regenerate` | înlocuiește codurile după reconfirmarea parolei |
| `POST` | `/api/v1/auth/email/verification/request` | retrimite verificarea pentru contul autentificat |
| `POST` | `/api/v1/auth/email/verification/confirm` | consumă linkul one-time de verificare |
| `POST` | `/api/v1/auth/password/reset/request` | răspuns generic și email de recuperare, dacă identitatea există |
| `POST` | `/api/v1/auth/password/reset/confirm` | schimbă parola și revocă toate sesiunile |
| `POST` | `/api/v1/telemetry/pdf-operations` | rezultat și durată, fără bytes PDF |

Exemplu de telemetrie acceptată:

```bash
curl --fail-with-body \
  --header 'Content-Type: application/json' \
  --data '{"operation":"merge","status":"success","duration_ms":125.5}' \
  http://localhost:8080/api/v1/telemetry/pdf-operations
```

Operația și statusul sunt enum-uri închise pentru a preveni cardinalitatea
necontrolată în Prometheus. Durata acceptată este finită și limitată la 24 de
ore.

Parolele au între 12 și 128 de caractere și sunt stocate exclusiv ca hash
Argon2id cu salt aleator. Cookie-ul de sesiune este `HttpOnly`, `SameSite=Strict`
și `Secure` implicit în afara configurației locale. Backend-ul păstrează numai
hash-urile tokenurilor de sesiune și CSRF, rotește sesiunea la refresh și
invalidează imediat JWT-ul asociat sesiunii vechi. JWT-urile expiră implicit în
15 minute și sunt reverificate față de sesiunea activă din PostgreSQL. Contractul
și modelul de amenințări sunt descrise în [documentația de autentificare](docs/authentication.md).
Schimbarea parolei incrementează versiunea globală a tokenurilor, revocă toate
sesiunile existente și emite o singură sesiune nouă. IP-ul validat și user-agent-ul
sunt păstrate pentru inventarul de dispozitive și evenimentele de audit.
După înrolarea unui passkey, login-ul corect cu parolă răspunde `202` cu un
challenge WebAuthn; cookie-ul și JWT-ul sunt emise numai după assertion valid
sau consumarea unui cod de backup.
Verificarea emailului și resetarea parolei sunt livrate printr-un outbox
PostgreSQL durabil și SMTP STARTTLS. Linkurile sunt semnate HMAC-SHA-256 cu o
cheie separată, nu sunt stocate în clar și sunt consumate atomic o singură dată.

## Contractul Web Worker

Protocolul curent este `1`. Merge primește între 1 și 64 de documente; Split și
Rotate primesc exact un document și intervale inclusive, numerotate de la 1.
La Rotate, lista goală selectează toate paginile, iar unghiurile acceptate sunt
90, 180 și 270 de grade în sens orar. Reorder primește o permutare completă:
fiecare pagină trebuie inclusă exact o dată.
Crop folosește coordonate în puncte PDF (`left, bottom, right, top`), validează
aria și impune încadrarea în `MediaBox` pentru fiecare pagină selectată.
Watermark inserează textul în content stream, cu poziție, mărime, rotație și
opacitate; textul ASCII folosește Helvetica/WinAnsi, iar textul Unicode
(inclusiv diacritice românești, simboluri europene, greacă și chirilică)
încorporează dinamic un font TrueType subset (`Type0`/`CIDFontType2` + `ToUnicode`).
Extract Text poate selecta intervale, limitează decompresia la 32 MiB per pagină
și livrează un fișier UTF-8 `text/plain`; PDF-urile scanate necesită OCR separat.
Extract Images exportă imaginile `/DCTDecode` ca JPEG fără recodare și
stream-urile 8-bit RGB/Grayscale (cu `/SMask` opțional) ca PNG, deduplicate pe
`ObjectId`.
Redact elimină real operatorii de text (inclusiv segmentele individuale `TJ`),
imaginile și adnotările care intersectează dreptunghiurile specificate, aplică
recursiv redactarea pe Form XObjects, desenează bare negre opace și elimină
obiectele rămase nefolosite.
Render Pages (`pdf-to-images`) randează paginile în Rust pur prin `hayro` (fără
C++/PDFium), cu limite anti-OOM de 64 de pagini și 64 MP per cerere, atât
pentru export PNG (72–300 DPI), cât și pentru previzualizările din UI.
Encrypt aplică criptare AES-256 (ISO 32000-2 V5/R6) cu cheie CSPRNG și
permisiuni granulare; Decrypt elimină protecția RC4, AES-128 sau AES-256.
Sign adaugă un update incremental ISO 32000-1 (`/ByteRange` + `adbe.pkcs7.detached`
ECDSA P-256 sau RSA-SHA256, cheie proprie PEM sau certificat auto-semnat
generat local + ștampilă vizuală Unicode opțională); Verify Signatures verifică
integritatea criptografică, acoperirea documentului și lanțul X.509 față de
certificatele CA rădăcină furnizate opțional.
Bundle ZIP împachetează local până la 512 fișiere rezultate într-o arhivă
PKZIP standard.
Annotate aplică până la 512 adnotări vectoriale per cerere (text Unicode cu
subset TrueType, highlight transparent `/BM /Multiply`, dreptunghi și traseu
freehand).
Inspect Forms și Fill Form citesc câmpurile AcroForm (text, checkbox, choice),
actualizează valorile, regenerează appearance stream-urile `/AP /N` cu suport
Unicode și pot aplica flatten opțional.
PDF/A-2b (`pdf_a` și `validate_pdf_a`) aplică transformări ISO 19005-2
(profil ICC sRGB `GTS_PDFA1`, XMP necomprimat sincronizat, substituire TrueType
pentru fonturi Base-14, LZW → Flate, eliminare JS/acțiuni automate) și rulează
10 verificări deterministe de conformitate.
Compare (`compare`) compară două PDF-uri în ordinea A/B, cu toleranță RGB
configurabilă și raport de diferențe vizuale (până la 32 pagini, 1600 px pe
latură și 64 MP per cerere). Zonele schimbate apar în PNG-uri roșii, albastre
sau magenta, cu previzualizare în UI și export ZIP.
N-Up (`nup`) așază conținutul vectorial al paginilor în foi noi, în ordine
stânga-dreapta, sus-jos, cu suport pentru CropBox și Rotate moștenite. Se
elimină interactivitatea PDF, inclusiv adnotările, formularele și navigarea
originală. Aplică Flatten înainte pentru a include aparențele câmpurilor.
Semne de carte (`set_bookmarks`) înlocuiește cuprinsul PDF cu o ierarhie de
titluri Unicode și destinații către pagini. O listă goală elimină cuprinsul.
OCR (`ocr`) randează PDF-ul local și recunoaște textul prin Tesseract WASM,
cu modele română și engleză (selectabile). Pentru română, formele istorice
cu sedilă sunt normalizate la caracterele moderne cu virgulă. Exportă un TXT
UTF-8 și, opțional, PDF-ul original cu un strat Unicode invizibil, selectabil, pe paginile fără
text extractibil. Paginile cu text existent sunt omise la adăugarea stratului,
dar rămân în exportul OCR text. Raportul afișează scorul de recunoaștere,
numărul de linii și starea fiecărei pagini. Limitele sunt 12 pagini, 144–240
DPI, 2400 px pe latură și 64 MP pe cerere.
[Tesseract.js 7.0.0](https://github.com/naptha/tesseract.js/tree/v7.0.0) și
[tessdata_fast 4.1.0](https://github.com/tesseract-ocr/tessdata_fast/tree/4.1.0)
sunt artefacte cu licență Apache-2.0, verificate prin SHA-256 în build-ul
Docker (vezi [fetch-ocr-assets.sh](scripts/fetch-ocr-assets.sh)); la rulare sunt
descărcate doar de la origin-ul propriu. Fișierele PDF și imaginile nu sunt
trimise către niciun serviciu OCR extern.
Flatten materializează appearance stream-urile câmpurilor `Widget`, elimină
`AcroForm` și păstrează adnotările non-formular; un widget fără aparență este
refuzat pentru a evita pierderea vizuală tăcută.
Operațiile au o limită cumulată de 256 MiB și refuză PDF-urile criptate.

```javascript
worker.postMessage(
  {
    protocol_version: 1,
    request_id: crypto.randomUUID(),
    operation: "split",
    document: pdfBytes,
    ranges: [{ start: 1, end: 3 }, { start: 8, end: 8 }],
  },
  [pdfBytes.buffer],
);
```

Răspunsurile includ `status`, `request_id`, `operation`, `duration_ms` și fie
`files` cu MIME type, fie `code` plus `message`. Contractul și exemplul Merge sunt descrise
în [documentația worker-ului](apps/pdf-worker/README.md).

## Observabilitate

Backend-ul scrie JSON structurat în stdout, inclusiv `request_id`, rută, status
și latență. NGINX folosește tot loguri JSON. Grafana Alloy descoperă numai
containerele proiectului Compose `wasm-pdf-editor` și le trimite către Loki.
Accesul la Docker trece printr-un proxy care permite numai citirea containerelor,
rețelelor și logurilor; Alloy nu montează socket-ul daemonului.

Prometheus colectează:

- `pdf_editor_http_requests_total`;
- `pdf_editor_http_request_duration_seconds`;
- `pdf_editor_operations_total`;
- `pdf_editor_operation_duration_seconds`;
- `pdf_editor_email_deliveries_total`;
- `pdf_editor_maintenance_deletions_total` și
  `pdf_editor_maintenance_runs_total`.

Folderul Grafana `PDF Editor` și dashboard-ul `PDF Editor · Overview` sunt
provisionate automat cu rate HTTP, succes/erori PDF, percentile de latență,
rezultatele livrării email, retenția datelor și loguri corelate.

## CI/CD

Workflow-ul `Test` rulează la push și pull request. Toate acțiunile GitHub sunt
fixate la commit SHA. Pipeline-ul blochează advisories Rust cunoscute, licențe
sau surse nepermise, secrete ajunse în istoricul Git și vulnerabilități de
severitate high/critical din imaginile finale; validează și ambele configurații
Compose, inclusiv overlay-ul de producție. După un test reușit pe `main`,
workflow-ul `Deploy` publică imaginile:

```text
ghcr.io/<owner>/<repository>-backend:sha-<commit>
ghcr.io/<owner>/<repository>-frontend:sha-<commit>
```

Tag-ul `latest` este publicat împreună cu SBOM și provenance. Când se
configurează secretele VPS, workflow-ul copiază un bundle verificat cu SHA-256
prin SSH cu host key pinning și rulează rollout-ul atomic, backup-ul obligatoriu,
health-check-ul și rollback-ul automat. Fără credențialele SSH, publicarea
imaginilor rămâne intenționat rezultatul final al pipeline-ului.

## Structura proiectului

```text
.
├── apps
│   ├── backend                 # Axum, PostgreSQL, migrations, metrics, tracing
│   ├── frontend                # Yew CSR și clientul Web Worker
│   └── pdf-worker              # adaptor wasm-bindgen și protocolul v1
├── crates
│   └── pdf-engine              # transformări PDF independente de runtime
├── docker
│   ├── backend/Dockerfile
│   └── frontend/Dockerfile
├── docs
│   ├── architecture.md
│   ├── deployment.md
│   └── roadmap.md
├── infra
│   ├── grafana                 # provisioning și dashboard
│   ├── loki/loki-config.yml
│   ├── nginx/nginx.conf
│   ├── prometheus/prometheus.yml
│   ├── alloy/config.alloy
│   └── caddy/Caddyfile
├── .github/workflows
│   ├── deploy.yml
│   └── test.yml
├── Cargo.toml                  # workspace și versiuni comune
├── Cargo.lock                  # build-uri reproductibile
├── docker-compose.yml
├── compose.production.yml       # secrets, migrare one-shot și Caddy HTTPS
└── rust-toolchain.toml
```

## Limite de producție ale versiunii curente

- UI-ul raportează telemetrie best-effort; nu raportează nume, bytes sau text
  extras din documente.
- Limita de 256 MiB reduce abuzul, dar memoria efectivă necesară poate depăși
  dimensiunea fișierului în timpul parsării. Limitele browserului rămân valabile.
- PDF-urile criptate sunt detectate automat de inspector și pot fi deblocate
  local în instrumentul **Deblochează PDF** înainte de alte transformări.
- Verificarea semnăturilor validează integritatea criptografică și lanțul X.509
  față de certificatele CA rădăcină furnizate explicit; certificatele
  auto-semnate sunt marcate explicit ca atare (fără pretenție de validare
  eIDAS QTSP sau TSA extern).
- Conversia și validarea PDF/A-2b acoperă structura ISO 19005-2 (header binar,
  OutputIntent sRGB, XMP sincronizat, substituire Base-14, eliminare JS/LZW);
  fonturile custom neîncorporate din PDF-urile externe sunt semnalate onest ca
  neconforme, iar veraPDF rămâne instrumentul de referință pentru audituri
  legale/instituționale formale.
- TLS este obligatoriu înainte de expunerea publică; autentificarea prin
  parolă/sesiune/JWT, passkeys, backup codes și rate limiting-ul distribuit sunt
  livrate în backend și UI. Verificarea emailului și recuperarea parolei sunt
  livrate prin SMTP/outbox durabil.
- Rolul PostgreSQL de runtime este separat de owner/migrator, iar datele de
  securitate expirate au retenție configurabilă și cleanup în loturi.
- Axum nativ este ținta server principală. Adaptorul Spin/WASI Preview 2
  acoperă health, identitatea curentă, lifecycle-ul sesiunilor, profilul și
  telemetria, cu capabilități PostgreSQL
  și SQLite. Portarea completă a integrărilor este următoarea etapă M4.

Vezi [roadmap-ul](docs/roadmap.md) pentru verticalele server-WASM rămase,
observabilitatea integrărilor și criteriile de finalizare. Verdictul și precondițiile de
go-live sunt în [auditul de securitate](docs/security-audit-2026-07-14.md).

## Licență

[MIT](LICENSE)
