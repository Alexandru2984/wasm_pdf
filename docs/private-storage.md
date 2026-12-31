# Istoric privat PDF

Istoricul este o integrare opțională a aplicației, dezactivată implicit. Toate
transformările PDF continuă să ruleze local prin WebAssembly. După verificarea
emailului, utilizatorul poate activa istoricul și poate salva individual un PDF
rezultat. Interfața afișează providerul, perioada de păstrare și limitele înainte
de upload. Cota este de 32 MiB/fișier, 128 MiB și 50 de fișiere/cont. Retenția
implicită este de 7 zile, configurabilă între 1 și 30 de zile pentru fișierele
salvate ulterior.

## Configurare

Pregătește un bucket dedicat, privat, fără acces public, versioning sau Object
Lock. În modul Amazon S3, backend-ul verifică la pornire că versioning nu a fost
activat niciodată. Acesta trebuie să rămână dezactivat pe durata utilizării.
Configurează o regulă de lifecycle pentru anularea uploadurilor multipart
incomplete, ca protecție suplimentară la avarii prelungite. Cheile trebuie să
permită exclusiv accesul la bucketul dedicat, cu permisiuni de citire/scriere,
listare și ștergere a obiectelor și anulare/listare multipart. Pentru AWS S3
sunt necesare `s3:GetBucketVersioning`, `s3:ListBucket`,
`s3:ListBucketMultipartUploads`, `s3:GetObject`, `s3:PutObject` și
`s3:DeleteObject`, `s3:AbortMultipartUpload` pe resursele corespunzătoare.

- R2 folosește endpointul S3 `https://<account-id>.r2.cloudflarestorage.com`,
  regiunea `auto` și criptarea la repaus gestionată de Cloudflare.
  [Documentație R2](https://developers.cloudflare.com/r2/reference/data-security/)
- Amazon S3 folosește endpointul regional HTTPS (de exemplu
  `https://s3.eu-central-1.amazonaws.com`), regiunea bucketului și SSE-S3
  AES-256 la upload.
  [Documentație S3](https://docs.aws.amazon.com/AmazonS3/latest/userguide/UsingServerSideEncryption.html)

Cheile se montează prin fișierele `storage_access_key_id` și
`storage_secret_access_key` în `SECRETS_DIR`, cu aceleași permisiuni ca
celelalte secrete citite de serviciul backend. Configurează în
`deployment.env` (valorile sunt exemple):

```dotenv
STORAGE_ENABLED=true
STORAGE_PROVIDER=r2
STORAGE_ENDPOINT=https://account-id.r2.cloudflarestorage.com
STORAGE_REGION=auto
STORAGE_BUCKET=private-pdf-history
STORAGE_RETENTION_DAYS=7
```

Scriptul `deploy-vps.sh` include automat overlay-ul `compose.storage.yml`
la activare. Pentru Compose manual, adaugă overlay-ul după fișierele obișnuite:

```bash
docker compose -f docker-compose.yml -f compose.production.yml \
  -f compose.storage.yml config --quiet
docker compose -f docker-compose.yml -f compose.production.yml \
  -f compose.storage.yml up -d
```

Configurația este legată durabil de bucket în PostgreSQL. Schimbarea endpointului,
regiunii, providerului sau bucketului necesită o migrare intenționată. Golește
istoricul înainte de dezactivarea serviciului sau de revenirea la o versiune fără
stocare. Backend-ul refuză pornirea în modul dezactivat cât timp există fișiere
înregistrate, pentru a evita oprirea silențioasă a retenției.

## Contract HTTP

Toate rutele `/api/v1/storage/*` cer un access token Bearer asociat unei sesiuni
active și unui email verificat. Răspunsurile sunt `Cache-Control: no-store`.

| Metodă | Rută | Acțiune |
| --- | --- | --- |
| GET | `/settings` | Provider, opt-in, retenție, cote |
| PUT | `/settings` | `{ "enabled": true/false }` |
| GET | `/objects` | Lista obiectelor disponibile ale contului |
| POST | `/objects` | Corp PDF binar, `X-PDF-Filename` base64url UTF-8, `X-PDF-Sha256` hex lowercase |
| GET | `/objects/{id}/download` | URL semnat pentru GET, valabil maximum 60 secunde |
| DELETE | `/objects/{id}` | `204` după verificarea ștergerii sau `202` pentru retry |

Backend-ul verifică dimensiunea, antetul PDF și SHA-256 calculat independent.
Uploadurile de peste 8 MiB folosesc părți multipart de maximum 8 MiB, fiecare
cu checksum de transport `Content-MD5`, acceptat de R2 și S3. Starea obiectului
este persistentă înainte de prima cerere externă. Numele cheilor sunt UUID-uri
aleatoare. Obiectele sunt livrate ca attachment prin URL semnat, fără cache.
Operațiile S3 au timeout, iar transferurile concurente sunt limitate la patru
per proces. Cotele includ rezervările și ștergerile încă neconfirmate.

Retenția, dezactivarea istoricului, anularea uploadului și ștergerea contului
sunt gestionate printr-o coadă durabilă în PostgreSQL. Un worker repetă
ștergerile nereușite, verifică absența obiectului prin `HEAD` și elimină
metadatele după confirmare. Un obiect expirat sau marcat pentru ștergere nu mai
primește URL-uri noi. URL-urile deja emise pot rămâne utilizabile până la
expirarea lor sau până la eliminarea efectivă a obiectului. Ștergerea poate fi
întârziată în caz de indisponibilitate a providerului sau a backend-ului.
Metricile HTTP existente acoperă rutele storage, iar
`pdf_editor_storage_deletions_total` contorizează încercările de ștergere
verificate și cele programate pentru retry. Backupurile PostgreSQL
pot păstra metadatele conform propriei politici de retenție.

## Teste

```bash
cargo test --workspace --locked
scripts/test-browser-e2e.sh wasm-pdf-frontend:ci wasm-pdf-backend:ci
E2E_STORAGE_PROVIDER=s3 scripts/test-browser-e2e.sh wasm-pdf-frontend:ci wasm-pdf-backend:ci
```

Suita pornește un PostgreSQL și un serviciu S3 compatibil SeaweedFS izolate,
cu date sintetice și chei generate pentru fiecare rundă. Verifică accesul
între conturi, opt-in, checksum, upload multipart, URL semnat, retenție și
ștergere, plus rezultatele PDF salvate prin UI Chrome. Configurația AWS/R2
reală se verifică separat într-un bucket de test al operatorului.
