# Asistent AI opțional

Întrebările cu surse din istoricul privat folosesc aceleași bugete și același
provider. Vezi [indexul privat RAG](private-rag.md).

Asistentul pentru chat, rezumare și reformulare este o integrare externă
separată de cele 27 de instrumente PDF locale. Integrarea este dezactivată
implicit și poate fi folosită de conturile cu email verificat.

## Fluxul utilizatorului

1. Extrage textul din PDF prin Extract Text sau OCR, în browser.
2. În panoul Asistent AI, încarcă rezultatul TXT local sau lipește un fragment.
   Textul poate fi editat sau redus la selecția din textarea. Previzualizarea
   locală acceptă fișiere TXT de până la 2 MiB. În modul Chat,
   schimburile anterioare sunt afișate și păstrate în memoria componentei.
3. Alege operația, verifică providerul, modelul, textul, cererea și limitele.
4. Confirmă transferul și trimite cererea. Acordul se resetează după trimitere
   sau după editarea datelor. Separat, poți șterge conversația locală.

Backend-ul transmite exclusiv textul selectat, cererea și schimburile afișate
în modul Chat, împreună cu instrucțiunile fixe ale operației și un identificator
pseudonim anti-abuz derivat din UUID-ul contului. Numele fișierului, PDF-ul,
emailul și cheile de semnare rămân în aplicație. Nu există upload automat al
rezultatelor, acces la istoricul R2/S3 sau instrumente externe disponibile
modelului.

## Provider și configurare

Contractul intern `Provider` separă generarea de rutele HTTP, autorizare și
bugetele PostgreSQL. Primul implementator este OpenAI, prin endpointul fix
HTTPS `https://api.openai.com/v1/responses`. Modelul este configurat de operator, iar disponibilitatea sa depinde de
proiectul și accesul din OpenAI API. Exemplul folosește `gpt-6-luna`, un model textual eficient
cu suport Responses. [Documentație model](https://developers.openai.com/api/docs/models/gpt-6-luna)

Creează un secret API dedicat proiectului și montează-l în fișierul
`ai_api_key` din `SECRETS_DIR`, cu aceleași permisiuni folosite pentru celelalte
secrete ale backend-ului. Exemplul de configurare pentru `deployment.env`
folosește următoarele valori.

```dotenv
AI_ENABLED=true
AI_PROVIDER=openai
AI_MODEL=gpt-6-luna
AI_MAX_OUTPUT_TOKENS=2048
AI_DAILY_ACCOUNT_REQUESTS=20
AI_DAILY_GLOBAL_REQUESTS=200
```

`deploy-vps.sh` include automat `compose.ai.yml` când integrarea este activată.
Overlay-ul poate fi inclus în Compose manual, după configurările obișnuite.

```bash
docker compose -f docker-compose.yml -f compose.production.yml \
  -f compose.ai.yml config --quiet
```

Cheia rămâne exclusiv în backend. Nu există endpoint configurabil de către
utilizator sau model transmis arbitrar. HTTP este permis doar în `APP_ENV=test`,
prin `AI_TEST_ENDPOINT`, pentru fixture-ul local al suitei E2E.

## Date și costuri

Requestul către OpenAI setează `store: false`, `stream: false`, `tools: []` și
`max_output_tokens`. Nu se folosesc conversații persistente, fișiere încărcate,
`previous_response_id` sau tool calls. Răspunsul este citit din item-urile
`message` cu rolul `assistant`, iar refuzurile și răspunsurile incomplete sunt
returnate distinct. [Responses API](https://developers.openai.com/api/reference/resources/responses/methods/create)

Aplicația nu persistă prompturi, texte PDF sau răspunsuri în PostgreSQL și nu le
include în loguri, metrici, telemetrie sau webhook-uri. `store: false` dezactivează
stocarea răspunsului pentru recuperare ulterioară prin API, însă providerul are
politici proprii de procesare și retenție. Logurile de monitorizare a abuzului
pot păstra conținutul până la 30 de zile în configurația implicită, cu excepțiile
prevăzute de politica providerului. O cerere deja transferată poate fi
procesată și după închiderea panoului sau ștergerea contului.
[Controale de date OpenAI](https://developers.openai.com/api/docs/guides/your-data)

Bugetele se rezervă tranzacțional în PostgreSQL înaintea apelului. Implicit,
există 20 de cereri pe cont și 200 de cereri în total pe zi UTC. Fiecare încercare
admisă consumă o rezervare, inclusiv în caz de timeout, anulare sau eroare a
providerului, deoarece apelul poate fi facturat. Duplicatele cu același UUID
sunt respinse înainte de un nou apel. Cheile de idempotency și contoarele sunt
păstrate șapte zile, fără textul cererii. Ștergerea contului elimină identificatorii
cererilor sale, dar nu reface bugetul comun deja consumat.

Limitele de input sunt 24 KiB de context, 4 KiB de cerere, maximum șase schimburi
anterioare și 32 KiB de text cumulat, înainte de serializarea structurii JSON.
Limita de output este configurabilă între 256 și 4096 tokeni. Cotele sunt limite
de încercări și dimensiune, iar prețul efectiv depinde de model și de tokenii
raportați de provider. [Tarife API](https://developers.openai.com/api/docs/pricing)

Sunt permise maximum patru apeluri concurente per proces. Timeoutul de conectare
este de 5 secunde, timeoutul HTTP de 40 de secunde și cel al rutei de 50 de
secunde. Răspunsurile providerului sunt limitate la 512 KiB. Redirecturile,
proxy-urile automate și retry-urile HTTP automate sunt dezactivate. Circuitul
per proces se deschide după trei eșecuri consecutive timp de 60 de secunde, apoi
permite o singură încercare de recuperare. Bugetele rămân comune tuturor
instanțelor backend care partajează PostgreSQL.

## API

Toate rutele `/api/v1/ai/*` necesită un Bearer access token valid pentru un cont
cu email verificat. Răspunsurile includ `Cache-Control: no-store`.

| Metodă | Rută | Acțiune |
| --- | --- | --- |
| GET | `/settings` | Provider, model, limite de text și output, cote zilnice și cereri disponibile |
| POST | `/generate` | Cerere explicită cu antetul `Idempotency-Key` (UUID nenul) |

Exemplu de corp pentru o cerere de rezumare.

```json
{
  "provider": "openai",
  "model": "gpt-6-luna",
  "consent": true,
  "operation": "summarize",
  "text": "Fragmentul selectat de utilizator.",
  "prompt": "Rezumă în două fraze, în română.",
  "history": []
}
```

Pentru `chat`, `prompt` conține întrebarea, iar `history` poate conține obiecte
`{ "question": "...", "answer": "..." }`. Pentru `summarize` și `rephrase`,
contextul este obligatoriu și istoricul este gol. Providerul și modelul trebuie
să coincidă cu configurația afișată înaintea confirmării.

Răspunsul are `status` (`complete`, `incomplete`, `refused`), `text` și `usage`
opțional (`input_tokens`, `output_tokens`). `400` indică date sau consimțământ
invalide, `403` cont neeligibil, `404` integrare dezactivată, `409` cerere
duplicată, `429` cotă sau rate limit, `503` indisponibilitate sau circuit deschis,
`504` timeout și `502` răspuns invalid sau respins de provider. Corpul erorii
providerului nu este propagat în UI sau loguri.

Metricile `pdf_editor_ai_requests_total`, `pdf_editor_ai_request_duration_seconds`
și `pdf_editor_ai_tokens_total` expun operații, rezultate, latențe și usage
numeric prin label-uri limitate. Niciun label nu conține prompturi, identificatori
ai utilizatorilor sau documente.

## Verificări

Suita `scripts/test-browser-e2e.sh` pornește un fixture Responses API separat,
pe bridge-ul Docker, cu chei sintetice. Testează autorizarea, consimțământul,
imutabilitatea providerului și modelului, selecția locală, chat, summarize,
rephrase, refuzuri, răspunsuri incomplete, cote concurente, idempotency,
circuitul deschis și eliminarea datelor de cotă ale contului. Ambele configurații
R2/S3 rulează e2e cu același contract AI. Un apel către un model OpenAI real
necesită cheia și bugetul operatorului, iar testele locale nu consumă credite.
