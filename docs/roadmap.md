# Roadmap către paritate 1:1

Roadmap-ul separă funcționalitățile în verticale verificabile. O componentă nu
este considerată livrată doar pentru că există o interfață sau un modul gol;
trebuie să aibă teste, observabilitate și modelul de securitate corespunzător.

## M0 · Fundație local-first — livrat

- workspace Rust și contracte comune;
- Merge, Split, Rotate, Reorder, Crop, Watermark, Extract Text și Flatten în
  motorul `pdf-engine`;
- Web Worker WASM și UI Yew;
- backend Axum pentru health și telemetrie;
- Prometheus LTS, Loki, Grafana Alloy și Grafana;
- containere de producție și pipeline-uri CI/CD.

## M1 · Paritate motor PDF

Operațiile vor fi adăugate individual în `pdf-engine`, fără dependențe de UI:

1. font embedded cu subset Unicode pentru watermark — livrat (DejaVu Sans subset dinamic `Type0`/`CIDFontType2` + `ToUnicode` CMap);
2. OCR pentru documente bazate pe imagini — livrat (Tesseract WASM local, modele română/engleză cu SHA-256 fixat, randare hayro, export TXT UTF-8 și strat Unicode invizibil opțional pe pagini fără text extractibil; limite 12 pagini/64 MP și teste browser cu scanare sintetică multilingvă);
3. suport pentru appearance matrices complexe la flatten — livrat (ISO 32000-1 §12.5.5);
4. redact cu eliminarea reală a conținutului, nu doar suprapunere vizuală — livrat (elimină operatorii de text, XObject-urile Image/Form și adnotările care intersectează zonele selectate, desenează bare opace și curăță obiectele orfane; ștergerea parțială la nivel de pixel într-o imagine raster necesită un engine de rasterizare);
5. semnare criptografică și validarea lanțului de certificate — livrat (PKCS#7 detached `adbe.pkcs7.detached` cu ECDSA P-256 și RSA-SHA256, update incremental cu `/ByteRange`, ștampilă vizuală Unicode opțională și verificare criptografică + validare lanț X.509 față de CA rădăcină furnizată; timestamping TSA RFC 3161 și revocare OCSP/CRL necesită integrare externă opțională);
6. conversie PDF/A cu validare de conformitate — livrat (ISO 19005-2 PDF/A-2b: profil ICC sRGB `GTS_PDFA1`, XMP necomprimat sincronizat cu `/Info`, substituire TrueType embedded pentru fonturile standard Base-14 neîncorporate, re-compresie LZW → Flate, eliminare JavaScript/acțiuni automate și validator determinist cu 10 reguli; fonturile custom neîncorporate sunt semnalate onest ca neconforme, iar veraPDF rămâne referința pentru audituri formale).

În plus față de punctele M1 de mai sus, motorul și interfața includ acum și
adnotare vectorială (text Unicode, highlight `/BM /Multiply`, dreptunghi și
desen/semnătură la mână liberă), inspectare și completare interactivă de
formulare AcroForm (cu regenerare `/AP /N` Unicode și flatten opțional),
randare CPU în Rust pur (`hayro`) și previzualizare live a PDF-ului rezultat.
Sunt livrate și comparația vizuală locală a două PDF-uri cu raport și PNG-uri
de diferențe, N-Up vectorial pentru tipărire și înlocuirea semnelor de carte
ierarhice Unicode cu destinații locale.

Fiecare operație necesită corpus de documente, teste pentru obiecte indirecte,
pagini moștenite, fonturi, imagini, formulare, documente corupte și limite de
memorie. Funcțiile care cer randare fidelă pot necesita un al doilea engine
compatibil WASM; alegerea se face pe baza acoperirii de licență și a testelor,
nu prin înlocuirea arbitrară a lui `lopdf`.

## M2 · Identitate și control acces

- PostgreSQL pentru utilizatori, credențiale și audit — fundație livrată;
- sesiuni server-side cu cookie `Secure`, `HttpOnly`, `SameSite` și protecție
  CSRF, plus JWT cu durată scurtă — livrat;
- WebAuthn/passkeys cu verificarea origin/RP ID, challenge server-side și
  protecție anti-replay — backend și UI livrate, inclusiv browser E2E real
  cu authenticator virtual Chrome;
- coduri de backup generate criptografic, afișate o singură dată, stocate numai
  sub formă de hash și consumate tranzacțional — backend livrat;
- rate limiting distribuit pe identitate, IP/sesiune și categorie de endpoint
  pentru fluxurile de autentificare — livrat;
- rotație/revocare și audit pentru register/login/refresh/logout — livrate;
- inventar și revocare dispozitive, schimbare parolă cu revocare globală,
  profil, ștergere cont și lifecycle MFA/passkey — backend și UI livrate;
- verificare email, recuperare parolă, outbox SMTP durabil și teste anti-replay
  end-to-end — livrate;
- rol PostgreSQL de runtime separat de owner/migrator, retenție în loturi și
  metrici de mentenanță — livrate;
- teste de autorizare negative și browser E2E WebAuthn — livrate pentru
  cookie-uri/CSRF, separarea conturilor și a sesiunilor, înregistrare și login
  passkey, origin invalid, replay, consumul concurent al codurilor de backup,
  rotație/revocare sesiuni, schimbare parolă, MFA, ștergere cont și rate limiting
  distribuit. Suita rulează cu PostgreSQL real în CI, în jobul frontend.

Înainte de implementare se fixează threat model-ul, schema de tenancy și
politicile de retenție. Endpoint-urile de identitate nu vor fi amestecate cu
motorul PDF client-side.

## M3 · Persistență și integrări backend

- adaptor `aws-sdk-s3` pentru R2/S3, cu multipart upload, checksum, criptare,
  URL-uri semnate cu durată scurtă și ștergere verificabilă — implementat,
  verificat E2E cu un serviciu S3 compatibil local. Activarea R2/S3 reală necesită
  configurarea bucketului și credentialelor;
- istoric opt-in și politici explicite de retenție — livrat pentru conturi cu
  email verificat, inclusiv UI, cote tranzacționale și ștergere la expirare,
  dezactivare sau ștergerea contului. Vezi [istoric privat](private-storage.md);
- webhooks semnate, idempotency keys, retry cu backoff și protecție anti-replay —
  livrat pentru evenimentele istoricului privat și test. Abonament per cont,
  destinații autorizate și protecție SSRF, outbox durabil, lease recuperabil,
  HMAC-SHA256, dead-letter și receptor de test cu deduplicare. Vezi
  [contractul webhook](signed-webhooks.md).
- interfață de provider pentru chat, summarize și rephrase — livrată cu
  adaptor OpenAI Responses, text ales local, consimțământ per cerere, bugete
  tranzacționale, idempotency, timeout, circuit breaker și metrici. Teste E2E
  cu provider izolat. Vezi [asistent AI](ai-provider.md).
- pipeline RAG cu separarea tenant-urilor, filtrarea conținutului și citarea
  surselor — livrat cu extracție locală pe pagini, indexare textuală PostgreSQL
  opt-in, căutare lexicală, acord separat pentru fragmente și citări validate.
  Vezi [indexul privat RAG](private-rag.md);
- timeouts, circuit breakers, bugete și metrici pentru toate apelurile externe.

Conținutul ajunge la backend sau la un provider AI numai după o acțiune
explicită a utilizatorului. Providerul și scopul transferului trebuie să fie
vizibile înainte de confirmare.

## M4 · Runtime server-WASM

Prima verticală M4.1 este implementată: contracte portabile în
`backend-core`, adaptor HTTP Spin/WASI Preview 2 cu health, identitatea
curentă (`/api/v1/auth/me`), telemetrie și OpenMetrics. Folosește
PostgreSQL prin host cu rol dedicat, validare JWT HS256 comună cu Axum,
rate limiting tranzacțional comun și metrici persistente între invocări.
Aceeași suită de contract și benchmark rulează local și în CI.
Vezi [runtime server-WASM](server-wasm.md).

M4.2 este implementată pentru lifecycle-ul sesiunilor și profil: refresh
și logout cu CSRF, emitere JWT în WASI, inventar de dispozitive, revocare
individuală/globală și actualizare profil. Funcțiile PostgreSQL comune
serializează mutațiile și scriu auditul atomic, iar contractele sunt
verificate în ambele runtime-uri, inclusiv curse și rollback de audit.

Ținta nativă rămâne referința de performanță și runtime-ul de producție.
Următoarele verticale extind adaptorul cu înregistrare și login,
schimbarea/recuperarea parolei, verificarea email, ștergerea contului,
passkeys, S3, webhooks și AI/RAG, inclusiv deadline-uri end-to-end și
observabilitatea acestor integrări.

Criterii de finalizare:

- aceeași suită de contract tests pe adaptorul nativ și cel WASM;
- fără dependențe native incompatibile ascunse în serviciile de domeniu;
- parity pentru autentificare, autorizare, timeouts și formatul metricilor;
- benchmark-uri publicate pentru cold start, latență și memorie.

## Cerințe transversale

Fiecare milestone trebuie să păstreze:

- loguri structurate fără date sensibile;
- label-uri Prometheus cu cardinalitate limitată;
- request/correlation ID de la edge la integrarea externă;
- dependency audit, SBOM, imagini non-root și secrete în afara imaginilor;
- teste unitare, de integrare, browser și end-to-end;
- migrații reversibile și documentație operațională înainte de rollout.
