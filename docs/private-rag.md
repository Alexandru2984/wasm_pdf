# Index privat și răspunsuri cu citări

RAG (retrieval-augmented generation) este disponibil pentru conturile cu email
verificat, când operatorul activează istoricul privat și integrarea AI. Indexul
textual din PostgreSQL și întrebările către OpenAI au acorduri distincte.

## Fluxul utilizatorului

1. Procesează un PDF local și salvează explicit rezultatul în istoricul privat.
2. În panoul „Index privat și răspunsuri cu surse”, pregătește indexarea. Backend-ul
   citește PDF-ul salvat din R2/S3, verifică dimensiunea și SHA-256, apoi îl
   returnează printr-o rută autentificată. Browserul verifică din nou SHA-256
   și extrage textul pagină cu pagină în Web Worker.
3. Examinează textul extras și confirmă stocarea sa în PostgreSQL. Pentru
   documente scanate, folosește OCR local și salvează PDF-ul căutabil.
4. Scrie o întrebare, restrânge opțional căutarea la un document și examinează
   fragmentele returnate. Căutarea nu contactează providerul AI.
5. Alege fragmentele relevante și confirmă transferul întrebării și al
   fragmentelor către providerul afișat. Răspunsul conține etichete de tip
   `[S1]` și sursele asociate, cu nume de PDF, pagină, text și descărcare
   autentificată prin URL semnat (60 secunde).

Poți elimina indexul unui PDF din același panou. Reindexarea înlocuiește atomic
fragmentele și invalidează identificatorii vechi.

## Activare

Configurarea urmează [istoricul privat](private-storage.md) și
[asistentul AI](ai-provider.md). Modelul de inferență trebuie să accepte
Responses API cu [Structured Outputs](https://developers.openai.com/api/docs/guides/structured-outputs).

În fișierul de configurare a deploymentului:

```dotenv
STORAGE_ENABLED=true
AI_ENABLED=true
RAG_ENABLED=true
```

`deploy-vps.sh` adaugă `compose.rag.yml` numai la activare. Validare locală
cu variabilele și secretele celorlalte două integrări deja configurate:

```bash
docker compose -f docker-compose.yml -f compose.production.yml \
  -f compose.storage.yml -f compose.ai.yml -f compose.rag.yml config --quiet
```

## Date, căutare și cote

- Migrarea `202607140009_private_rag.sql` păstrează metadatele indexului,
  fragmentele și vectorii textuali PostgreSQL. Fiecare interogare verifică
  proprietarul, opt-in-ul istoricului, starea, expirarea și, pentru indexare,
  SHA-256 al PDF-ului.
- Fragmentele rămân în pagina sursă, au până la 1.800 de octeți și suprapunere
  de până la 200 de octeți. Se normalizează spațiile și se elimină
  caracterele de control. Căutarea folosește configurația `simple`,
  normalizare Unicode a accentelor, termeni români/englezi uzuali filtrați,
  maximum 32 de termeni și `ts_rank_cd` cu index GIN.
  Referințe PostgreSQL pentru [căutare și ranking](https://www.postgresql.org/docs/18/textsearch-controls.html)
  și [indexuri GIN](https://www.postgresql.org/docs/current/textsearch-indexes.html).
- Limite per indexare: 128 de pagini consecutive, 128 KiB text extras, 256 KiB
  fragmente și 512 fragmente per PDF. Limite per cont: 20 de PDF-uri indexate
  și 2 MiB de fragmente, verificate în tranzacție. Căutarea returnează maximum
  șase fragmente, iar întrebarea are maximum 4 KiB.
- Implementarea folosește relevanță lexicală. Nu necesită embeddings sau un
  serviciu vectorial extern. Sinonimele și întrebările fără termeni comuni
  pot necesita reformulare. SHA-256 confirmă identitatea PDF-ului; textul
  și referințele de pagină sunt furnizate de clientul autentificat. Un client
  API modificat poate furniza text diferit de cel extras de aplicația oficială.
- Un trigger PostgreSQL șterge indexul când PDF-ul devine indisponibil,
  inclusiv la dezactivarea istoricului. Expirarea exclude imediat documentul
  din căutare, iar mentenanța elimină datele expirate. Ștergerea contului
  cascadează la index și fragmente. Copiile de siguranță ale PostgreSQL
  urmează politica existentă de retenție a backupurilor.
- Providerul primește întrebarea, etichete temporare, pagini, fragmentele
  bifate și identificatorul pseudonim anti-abuz. Numele de fișier și
  identificatorii documentelor rămân în aplicație. Se aplică aceleași bugete
  AI, limită de 12 generări/minut per cont, idempotency, timeout și circuit
  breaker ca în asistentul AI.
- Backend-ul validează JSON-ul structurat, lista citărilor și referințele din
  text. Citările necunoscute, absente sau inconsistente produc HTTP 502;
  răspunsurile incomplete și lipsa dovezilor au stări distincte. Validarea
  identificatorilor permite verificarea surselor de către utilizator;
  corectitudinea factuală a interpretării rămâne dependentă de model.

## API

Toate rutele necesită Bearer token pentru un cont activ cu email verificat și
returnează `Cache-Control: no-store`.

| Metodă | Rută relativă la `/api/v1/rag` | Contract |
| --- | --- | --- |
| GET | `/settings` | Cote și modelul AI configurat |
| GET | `/documents` | PDF-urile disponibile și metadatele indexurilor |
| GET | `/documents/{id}/pdf` | PDF salvat, verificat și `X-PDF-Sha256` |
| PUT | `/documents/{id}/index` | `consent`, `sha256`, `pages: [{page_number, text}]` |
| DELETE | `/documents/{id}/index` | Eliminarea indexului |
| POST | `/search` | `question`, `document_ids` (listă, goală pentru toate) |
| POST | `/answer` | `provider`, `model`, `consent`, `question`, `source_ids`; UUID în `Idempotency-Key` |

La generare, backend-ul recitește exact fragmentele selectate și verifică
disponibilitatea lor, înainte să rezerve bugetul și să contacteze providerul.
Răspunsul include `status`, `answer`, `citations` și usage când providerul
îl furnizează. Metricile AI existente folosesc și operația `rag`; mentenanța
expune categoria `rag_documents`.

## Verificare

Suita Rust acoperă extragerea pe pagini, limitele, Unicode, chunking și
validarea citărilor. Testele browser E2E folosesc documente sintetice,
PostgreSQL, storage compatibil S3 și un fixture Responses API izolat.
Activarea pe un bucket și un model real necesită configurarea lor de către
operator.
