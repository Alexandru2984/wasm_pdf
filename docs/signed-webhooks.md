# Webhook-uri semnate

Integrarea este dezactivată implicit. Fiecare cont cu email verificat poate
activa explicit un webhook către un receptor autorizat și poate consulta
ultimele 50 de livrări. Activarea este independentă de istoricul privat.
Procesarea locală a PDF-urilor nu generează notificări de stocare.

## Configurare

Operatorul autorizează maximum 16 origini HTTPS exacte (host DNS, port 443).
Originea trebuie să aparțină unei integrări de încredere. Backend-ul validează
URL-ul și toate adresele IP rezolvate la fiecare livrare, fixează răspunsul DNS
pentru conexiunea HTTP și păstrează hostname-ul pentru TLS. Redirecturile,
proxy-urile automate, adresele nepublice, IP-urile literale, credențialele,
query-urile și fragmentele URL sunt respinse. HTTP privat este disponibil
exclusiv în `APP_ENV=test`, pe origini autorizate explicit. Modelul de protecție
SSRF urmează recomandările [OWASP](https://cheatsheetseries.owasp.org/cheatsheets/Server_Side_Request_Forgery_Prevention_Cheat_Sheet.html).

Creează fișierul `webhook_signing_key` în `SECRETS_DIR` cu un secret aleatoriu
de cel puțin 32 de octeți, distinct de cheile JWT și email. Montează-l cu
aceleași permisiuni folosite pentru secretele backend-ului. Exemplu pentru
`deployment.env`:

```dotenv
WEBHOOKS_ENABLED=true
WEBHOOK_ALLOWED_ORIGINS=https://hooks.example.com,https://events.example.com
```

`deploy-vps.sh` include automat `compose.webhooks.yml` când integrarea este
activată. Overlay-ul poate fi inclus și în Compose manual, după configurările
obișnuite (`compose.storage.yml` rămâne opțional).

```bash
docker compose -f docker-compose.yml -f compose.production.yml \
  -f compose.webhooks.yml config --quiet
```

Secretul receptorului este derivat per abonament prin HMAC-SHA256 din cheia
master și UUID-ul abonamentului. PostgreSQL păstrează identificatorii și
amprenta cheii master. Secretul de semnare este afișat la crearea abonamentului
(sau la repetarea aceleiași cereri idempotente), iar GET nu îl include. Rotirea
secretului individual se face prin dezactivarea și crearea unui abonament nou.
Înaintea schimbării cheii master, revocă abonamentele existente și folosește
aceeași configurație pe toate instanțele backend.

## Evenimente și management HTTP

- `pdf.saved` apare după ce backend-ul verifică uploadul și publică obiectul.
- `pdf.deleted` apare după ștergerea verificată a unui obiect publicat anterior,
  inclusiv la expirare sau dezactivarea istoricului.
- `webhook.test` permite verificarea receptorului din UI sau API.

Evenimentele de stocare sunt inserate în outbox în aceeași tranzacție PostgreSQL
cu modificarea stării obiectului. Payload-ul conține versiunea, ID-ul și tipul
evenimentului, momentul creării și ID-ul opac al documentului (`null` pentru
un test). Conținutul PDF, numele fișierului, checksumul și datele de identitate
ale contului rămân în aplicație. Exemplu de payload:

```json
{
  "version": 1,
  "id": "00000000-0000-4000-8000-000000000001",
  "type": "pdf.saved",
  "created_at": "2026-07-14T12:00:00Z",
  "object_id": "00000000-0000-4000-8000-000000000002"
}
```

Toate rutele `/api/v1/webhooks` necesită un Bearer access token valid pentru
un cont cu email verificat și răspund cu `Cache-Control: no-store`.

| Metodă | Rută | Acțiune |
| --- | --- | --- |
| GET | `/` | Origini autorizate și abonament activ al contului |
| POST | `/` | Creează abonamentul din `{ "target_url": "https://hooks.example.com/pdf" }` |
| DELETE | `/{id}` | Revocă abonamentul și anulează livrările rămase |
| POST | `/{id}/test` | Programează un eveniment de test |
| GET | `/deliveries` | Ultimele 50 de livrări, starea, încercările și ultimul status |

Cererile POST cer antetul `Idempotency-Key` cu UUID nenul. Repetarea unei cereri
de creare cu aceeași cheie și destinație returnează același abonament și secret
(`201`). O creare conflictuală returnează `409`. Pentru test, aceeași cheie
returnează același `event_id` (`202`) în intervalul de retenție a livrării.
Dezactivarea sau ștergerea contului revocă abonamentul și elimină outbox-ul.
O cerere HTTP deja începută poate ajunge la receptor înaintea revocării.

## Contractul receptorului

Livrarea este HTTP POST cu `Content-Type: application/json`. Fiecare cerere are
următoarele antete:

| Antet | Valoare |
| --- | --- |
| `Webhook-Id` | UUID-ul stabil al evenimentului |
| `Idempotency-Key` | Același UUID |
| `Webhook-Timestamp` | Timpul Unix în secunde, pentru încercarea curentă |
| `Webhook-Signature` | `v1=` urmat de HMAC-SHA256 în hex lowercase |

HMAC-ul este calculat peste octeții exacți `timestamp.id.body`, cu secretul
receptorului decodat din base64url. Verifică semnătura înainte de parsarea
JSON, cu o fereastră temporală de cel mult 300 de secunde. Exemplu Node.js:

```js
import { createHmac, timingSafeEqual } from "node:crypto";

function verifyWebhook(headers, rawBody, secret) {
  const id = headers["webhook-id"];
  const ts = headers["webhook-timestamp"];
  const supplied = headers["webhook-signature"];
  if (typeof id !== "string" ||
      !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(id) ||
      headers["idempotency-key"] !== id ||
      typeof ts !== "string" || !/^\d+$/.test(ts) ||
      Math.abs(Date.now() / 1000 - Number(ts)) > 300 ||
      typeof supplied !== "string" || !/^v1=[0-9a-f]{64}$/.test(supplied)) return false;

  const key = Buffer.from(secret, "base64url");
  if (key.length !== 32) return false;
  const expected = createHmac("sha256", key)
    .update(`${ts}.${id}.`).update(rawBody).digest();
  return timingSafeEqual(expected, Buffer.from(supplied.slice(3), "hex"));
}
```

După verificare, parsează JSON și confirmă că `body.id` coincide cu antetul și
`body.version` este 1. Pentru protecție anti-replay durabilă, receptorul trebuie
să înregistreze UUID-ul într-un tabel cu constrângere unică și să aplice efectul
în aceeași tranzacție. Un eveniment deja procesat primește din nou HTTP `2xx`
fără repetarea efectului. Păstrează ID-urile cel puțin șapte zile, astfel încât
retry-urile și retransmisiile să rămână idempotente.

Livrarea este at-least-once, iar ordinea evenimentelor nu este garantată.
Corpul și UUID-ul rămân identice la retry, cu timestamp și semnătură noi.
Workerii folosesc `FOR UPDATE SKIP LOCKED` și lease de 60 de secunde, cu token
unic pentru fiecare încercare. O cădere a procesului poate fi recuperată după
expirarea lease-ului. Maximum patru livrări sunt active per proces, cu timeout
DNS de 3 secunde și timeout HTTP de 10 secunde.

Un HTTP `2xx` confirmă livrarea. Erorile de transport și DNS, `408`, `425`,
`429` și `5xx` sunt reîncercate de maximum șase ori în total, cu backoff
exponențial (5, 10, 20, 40, 80 secunde) și suport pentru `Retry-After` numeric,
limitat la o oră. Celelalte statusuri și destinațiile nepermise sunt terminale.
Livrările expiră după 24 de ore, iar istoricul/deduplicarea la expeditor sunt
păstrate șapte zile. Dezactivarea globală oprește workerul, iar livrările vechi
expiră. Metricile `pdf_editor_webhook_deliveries_total` au label-uri limitate
`sent`, `retry` și `dead`.

## Verificări

Suita `scripts/test-browser-e2e.sh` pornește un receptor de test izolat pe
bridge-ul Docker, cu secrete sintetice și un serviciu S3 compatibil local.
Acoperă accesul între conturi, opt-in, destinații DNS private, redirecturi,
semnături HMAC, timestamp expirat, deduplicare, retry, lease expirat, dead-letter,
evenimente de salvare și ștergere, revocarea la ștergerea contului și UI Chrome.
Destinațiile HTTPS reale se validează separat într-un mediu de integrare.
