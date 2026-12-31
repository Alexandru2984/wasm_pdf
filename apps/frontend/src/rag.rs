use std::collections::BTreeSet;

use gloo::net::http::Request;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement, InputEvent};
use yew::prelude::*;

use crate::{
    auth::{AuthSession, authorized_empty, authorized_get, parse_success},
    format_bytes,
    worker::{self, WorkerRequest, WorkerResponse},
};

const API: &str = "/api/v1/rag";

#[derive(Clone, Deserialize, PartialEq)]
struct AiSettings {
    provider: String,
    provider_name: String,
    model: String,
    remaining_requests: u32,
}

#[derive(Clone, Deserialize, PartialEq)]
struct Settings {
    ai: AiSettings,
    max_pages: usize,
    max_text_bytes: usize,
    max_documents: u32,
    max_account_index_bytes: u64,
    max_sources: usize,
    max_question_bytes: usize,
}

#[derive(Clone, Deserialize, PartialEq)]
struct Document {
    id: Uuid,
    filename: String,
    page_count: Option<u32>,
    chunk_count: Option<u32>,
    text_bytes: Option<u64>,
}

#[derive(Clone, Serialize, PartialEq)]
struct PageText {
    page_number: u32,
    text: String,
}

#[derive(Clone, PartialEq)]
struct Prepared {
    id: Uuid,
    filename: String,
    checksum: String,
    pages: Vec<PageText>,
}

#[derive(Deserialize)]
struct Indexed {
    page_count: u32,
    chunk_count: u32,
}

#[derive(Clone, Deserialize, PartialEq)]
struct Source {
    id: Uuid,
    document_id: Uuid,
    filename: String,
    page_number: u32,
    excerpt: String,
}

#[derive(Clone, Deserialize, PartialEq)]
struct Citation {
    label: String,
    #[serde(flatten)]
    source: Source,
}

#[derive(Clone, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum AnswerStatus {
    Complete,
    NoEvidence,
    Incomplete,
    Refused,
}

impl AnswerStatus {
    fn label(&self) -> &'static str {
        match self {
            Self::Complete => "Răspuns cu surse",
            Self::NoEvidence => "Surse insuficiente",
            Self::Incomplete => "Răspuns incomplet",
            Self::Refused => "Cerere refuzată",
        }
    }
}

#[derive(Clone, Deserialize, PartialEq)]
struct CitedAnswer {
    status: AnswerStatus,
    answer: String,
    citations: Vec<Citation>,
}

#[derive(Deserialize)]
struct SignedDownload {
    url: String,
}

#[derive(Properties, PartialEq)]
pub struct RagProps {
    pub session: AuthSession,
    pub history_revision: u32,
}

#[derive(Clone, Default, PartialEq)]
struct Query {
    question: String,
    document: Option<Uuid>,
    sources: Vec<Source>,
    selected: BTreeSet<Uuid>,
    consent: bool,
    searched: bool,
}

impl Query {
    fn clear_sources(&mut self) {
        self.sources.clear();
        self.selected.clear();
        self.consent = false;
        self.searched = false;
    }
}

enum Action {
    Index(Prepared),
    Delete(Uuid),
    Search(Query),
    Answer(Query),
    Download(Uuid),
}

enum ActionResult {
    Indexed(Indexed),
    Deleted,
    Sources(Vec<Source>),
    Answer(CitedAnswer),
    Link(Uuid, String),
}

async fn get_settings(token: &str) -> Result<Option<Settings>, String> {
    let response = Request::get(&format!("{API}/settings"))
        .header("Authorization", &format!("Bearer {token}"))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status() == 404 {
        return Ok(None);
    }
    parse_success(response).await.map(Some)
}

async fn perform(action: Action, token: &str, settings: &Settings) -> Result<ActionResult, String> {
    let authorization = format!("Bearer {token}");
    match action {
        Action::Index(prepared) => {
            let response = Request::put(&format!("{API}/documents/{}/index",prepared.id)).header("Authorization", &authorization)
                .json(&serde_json::json!({"consent":true,"sha256":prepared.checksum,"pages":prepared.pages})).map_err(|error| error.to_string())?
                .send().await.map_err(|error| error.to_string())?;
            parse_success(response).await.map(ActionResult::Indexed)
        }
        Action::Delete(id) => {
            authorized_empty("DELETE", &format!("{API}/documents/{id}/index"), token).await?;
            Ok(ActionResult::Deleted)
        }
        Action::Search(query) => {
            let documents: Vec<Uuid> = query.document.into_iter().collect();
            let response = Request::post(&format!("{API}/search"))
                .header("Authorization", &authorization)
                .json(&serde_json::json!({"question":query.question,"document_ids":documents}))
                .map_err(|error| error.to_string())?
                .send()
                .await
                .map_err(|error| error.to_string())?;
            parse_success(response).await.map(ActionResult::Sources)
        }
        Action::Answer(query) => {
            let ids: Vec<Uuid> = query
                .sources
                .iter()
                .filter(|source| query.selected.contains(&source.id))
                .map(|source| source.id)
                .collect();
            let response = Request::post(&format!("{API}/answer")).header("Authorization", &authorization)
                .header("Idempotency-Key",&Uuid::new_v4().to_string())
                .json(&serde_json::json!({"provider":settings.ai.provider,"model":settings.ai.model,"consent":query.consent,"question":query.question,"source_ids":ids})).map_err(|error|error.to_string())?
                .send().await.map_err(|error|error.to_string())?;
            parse_success(response).await.map(ActionResult::Answer)
        }
        Action::Download(id) => {
            let response: SignedDownload =
                authorized_get(&format!("/api/v1/storage/objects/{id}/download"), token).await?;
            Ok(ActionResult::Link(id, response.url))
        }
    }
}

async fn pdf_request(token: &str, id: Uuid) -> Result<(WorkerRequest, String), String> {
    let response = Request::get(&format!("{API}/documents/{id}/pdf"))
        .header("Authorization", &format!("Bearer {token}"))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.ok() {
        return parse_success::<serde_json::Value>(response)
            .await
            .and(Err("PDF indisponibil.".to_owned()));
    }
    let checksum = response
        .headers()
        .get("x-pdf-sha256")
        .ok_or_else(|| "Lipsește amprenta PDF-ului.".to_owned())?;
    let bytes = response.binary().await.map_err(|error| error.to_string())?;
    if hex::encode(Sha256::digest(&bytes)) != checksum {
        return Err("Amprenta PDF-ului diferă de documentul salvat.".to_owned());
    }
    Ok((
        WorkerRequest::ExtractText {
            request_id: Uuid::new_v4().to_string(),
            document: js_sys::Uint8Array::from(bytes.as_slice()),
            ranges: Vec::new(),
            index_pages: true,
        },
        checksum,
    ))
}

fn extracted_pages(response: Result<WorkerResponse, String>) -> Result<Vec<PageText>, String> {
    match response? {
        WorkerResponse::Success { files, .. } => {
            let pages = files
                .into_iter()
                .map(|file| {
                    let page_number = file
                        .page_number
                        .ok_or_else(|| "Lipsește pagina sursă.".to_owned())?;
                    let text = String::from_utf8(file.bytes.to_vec())
                        .map_err(|_| "Text extras invalid.".to_owned())?;
                    Ok(PageText { page_number, text })
                })
                .collect::<Result<Vec<_>, String>>()?;
            if pages.iter().all(|page| page.text.trim().is_empty()) {
                return Err(
                    "PDF-ul nu conține text. Aplică OCR local și salvează PDF-ul căutabil."
                        .to_owned(),
                );
            }
            Ok(pages)
        }
        WorkerResponse::Error { message, .. } => Err(message),
        _ => Err("Răspuns neașteptat de la worker.".to_owned()),
    }
}

#[function_component(RagPanel)]
pub fn rag_panel(props: &RagProps) -> Html {
    let settings = use_state(|| None::<Settings>);
    let documents = use_state(Vec::<Document>::new);
    let prepared = use_state(|| None::<Prepared>);
    let index_consent = use_state(|| false);
    let query = use_state(Query::default);
    let answer = use_state(|| None::<CitedAnswer>);
    let link = use_state(|| None::<(Uuid, String)>);
    let busy = use_state(|| false);
    let loading = use_state(|| false);
    let error = use_state(|| None::<String>);
    let notice = use_state(|| None::<String>);
    let generation = use_mut_ref(|| 0_u64);
    let refresh = {
        let token = props.session.access_token.clone();
        let settings = settings.clone();
        let documents = documents.clone();
        let prepared = prepared.clone();
        let index_consent = index_consent.clone();
        let query = query.clone();
        let answer = answer.clone();
        let link = link.clone();
        let loading = loading.clone();
        let error = error.clone();
        let generation = generation.clone();
        Callback::from(move |()| {
            let revision = {
                let mut revision = generation.borrow_mut();
                *revision = revision.wrapping_add(1);
                *revision
            };
            let mut next = (*query).clone();
            next.clear_sources();
            next.document = None;
            query.set(next);
            prepared.set(None);
            index_consent.set(false);
            answer.set(None);
            link.set(None);
            error.set(None);
            loading.set(true);
            let token = token.clone();
            let settings = settings.clone();
            let documents = documents.clone();
            let loading = loading.clone();
            let error = error.clone();
            let generation = generation.clone();
            spawn_local(async move {
                let result = async {
                    let current = get_settings(&token).await?;
                    let docs = if current.is_some() {
                        authorized_get(&format!("{API}/documents"), &token).await?
                    } else {
                        Vec::new()
                    };
                    Ok::<_, String>((current, docs))
                }
                .await;
                if *generation.borrow() != revision {
                    return;
                }
                match result {
                    Ok((current, docs)) => {
                        settings.set(current);
                        documents.set(docs);
                    }
                    Err(message) => error.set(Some(message)),
                }
                loading.set(false);
            });
        })
    };
    {
        let refresh = refresh.clone();
        use_effect_with(props.history_revision, move |_| {
            refresh.emit(());
            || ()
        });
    }
    let prepare = {
        let token = props.session.access_token.clone();
        let prepared = prepared.clone();
        let index_consent = index_consent.clone();
        let busy = busy.clone();
        let error = error.clone();
        let notice = notice.clone();
        let generation = generation.clone();
        Callback::from(move |(id, filename): (Uuid, String)| {
            let revision = *generation.borrow();
            prepared.set(None);
            index_consent.set(false);
            error.set(None);
            notice.set(None);
            busy.set(true);
            let token = token.clone();
            let prepared = prepared.clone();
            let error = error.clone();
            let busy = busy.clone();
            let generation = generation.clone();
            spawn_local(async move {
                match pdf_request(&token, id).await {
                    Ok((request, checksum)) => {
                        if *generation.borrow() != revision {
                            busy.set(false);
                            return;
                        }
                        let prepared = prepared.clone();
                        let worker_error = error.clone();
                        let worker_busy = busy.clone();
                        let generation = generation.clone();
                        let callback = Callback::from(move |response| {
                            if *generation.borrow() == revision {
                                match extracted_pages(response) {
                                    Ok(pages) => prepared.set(Some(Prepared {
                                        id,
                                        filename: filename.clone(),
                                        checksum: checksum.clone(),
                                        pages,
                                    })),
                                    Err(message) => worker_error.set(Some(message)),
                                }
                            }
                            worker_busy.set(false);
                        });
                        if let Err(message) = worker::dispatch(request, callback) {
                            error.set(Some(message));
                            busy.set(false);
                        }
                    }
                    Err(message) => {
                        if *generation.borrow() == revision {
                            error.set(Some(message));
                        }
                        busy.set(false);
                    }
                }
            });
        })
    };
    let run = {
        let token = props.session.access_token.clone();
        let settings = settings.clone();
        let documents = documents.clone();
        let prepared = prepared.clone();
        let index_consent = index_consent.clone();
        let query = query.clone();
        let answer = answer.clone();
        let link = link.clone();
        let busy = busy.clone();
        let error = error.clone();
        let notice = notice.clone();
        let generation = generation.clone();
        Callback::from(move |action: Action| {
            let Some(current) = (*settings).clone() else {
                return;
            };
            let revision = *generation.borrow();
            let changed_index = matches!(&action, Action::Index(_) | Action::Delete(_));
            let searching = matches!(&action, Action::Search(_));
            let answering = matches!(&action, Action::Answer(_));
            if searching || changed_index {
                let mut next = (*query).clone();
                next.clear_sources();
                query.set(next);
                answer.set(None);
                link.set(None);
            }
            if answering {
                let mut next = (*query).clone();
                next.consent = false;
                query.set(next);
                answer.set(None);
                link.set(None);
            }
            if changed_index {
                index_consent.set(false);
            }
            busy.set(true);
            error.set(None);
            notice.set(None);
            let token = token.clone();
            let settings = settings.clone();
            let documents = documents.clone();
            let prepared = prepared.clone();
            let query = query.clone();
            let answer = answer.clone();
            let link = link.clone();
            let busy = busy.clone();
            let error = error.clone();
            let notice = notice.clone();
            let generation = generation.clone();
            spawn_local(async move {
                let result = perform(action, &token, &current).await;
                if *generation.borrow() != revision {
                    busy.set(false);
                    return;
                }
                match result {
                    Ok(ActionResult::Indexed(indexed)) => {
                        prepared.set(None);
                        notice.set(Some(format!(
                            "Index creat: {} pagini, {} fragmente.",
                            indexed.page_count, indexed.chunk_count
                        )));
                    }
                    Ok(ActionResult::Deleted) => {
                        prepared.set(None);
                        notice.set(Some("Indexul a fost eliminat.".to_owned()));
                    }
                    Ok(ActionResult::Sources(sources)) => {
                        let mut next = (*query).clone();
                        next.selected = sources.iter().map(|source| source.id).collect();
                        next.sources = sources;
                        next.searched = true;
                        next.consent = false;
                        query.set(next);
                    }
                    Ok(ActionResult::Answer(value)) => answer.set(Some(value)),
                    Ok(ActionResult::Link(id, url)) => link.set(Some((id, url))),
                    Err(message) => error.set(Some(message)),
                }
                if changed_index {
                    match authorized_get(&format!("{API}/documents"), &token).await {
                        Ok(docs) if *generation.borrow() == revision => documents.set(docs),
                        Err(message) if *generation.borrow() == revision => {
                            error.set(Some(message));
                        }
                        _ => {}
                    }
                }
                if answering
                    && let Ok(current) = get_settings(&token).await
                    && *generation.borrow() == revision
                {
                    settings.set(current);
                }
                busy.set(false);
            });
        })
    };
    let Some(current) = &*settings else {
        return if let Some(message) = &*error {
            html! {<section class="account-panel"><p class="notice error" role="alert">{message}</p><button class="inline-action" onclick={refresh.reform(|_|())}>{"Reîncearcă indexul privat"}</button></section>}
        } else {
            Html::default()
        };
    };
    let disabled = *busy || *loading;
    let indexed_count = documents
        .iter()
        .filter(|doc| doc.chunk_count.is_some())
        .count();
    let indexed_bytes: u64 = documents.iter().filter_map(|doc| doc.text_bytes).sum();
    let can_search = !disabled
        && !query.question.trim().is_empty()
        && query.question.len() <= current.max_question_bytes
        && indexed_count > 0;
    let can_answer = can_search
        && query.consent
        && !query.selected.is_empty()
        && query.selected.len() <= current.max_sources
        && current.ai.remaining_requests > 0;
    html! {
        <section class="account-panel ai-panel" id="rag-panel" aria-labelledby="rag-title">
            <div class="section-heading compact-heading"><h2 id="rag-title">{"Index privat și răspunsuri cu surse"}</h2><button class="inline-action" type="button" disabled={disabled} onclick={refresh.reform(|_|())}>{"Actualizează documentele"}</button></div>
            <p>{format!("{} / {} documente indexate · {} / {} text. Extracție locală, maximum {} pagini și {} per PDF.",indexed_count,current.max_documents,format_bytes(indexed_bytes),format_bytes(current.max_account_index_bytes),current.max_pages,format_bytes(current.max_text_bytes as u64))}</p>
            if documents.is_empty() { <p>{"Salvează un PDF în istoricul privat pentru a-l indexa."}</p> }
            <div class="download-list" id="rag-documents">
                {for documents.iter().map(|doc| { let id=doc.id;let name=doc.filename.clone(); html!{
                    <div class="chain-bar" key={id.to_string()}>
                        <span>{&doc.filename}</span>
                        if let Some(count)=doc.chunk_count {<small>{format!("{} pagini · {} fragmente",doc.page_count.unwrap_or_default(),count)}</small>}
                        <button type="button" class="inline-action rag-prepare" disabled={disabled} onclick={prepare.reform(move |_|(id,name.clone()))}>{if doc.chunk_count.is_some(){"Pregătește reindexarea"}else{"Pregătește indexarea locală"}}</button>
                        if doc.chunk_count.is_some() {<button type="button" class="inline-action rag-delete-index" disabled={disabled} onclick={run.reform(move |_|Action::Delete(id))}>{"Elimină indexul"}</button>}
                    </div>
                }})}
            </div>
            if let Some(value)=&*prepared {
                <div id="rag-prepared" class="ai-fields">
                    <h3>{format!("Previzualizare text · {}",value.filename)}</h3>
                    <p>{format!("{} pagini. Textul extras va fi stocat în PostgreSQL și șters odată cu expirarea sau revocarea PDF-ului.",value.pages.len())}</p>
                    <div class="rag-preview">{for value.pages.iter().map(|page|html!{<details><summary>{format!("Pagina {} · {} octeți",page.page_number,page.text.len())}</summary><pre class="rag-excerpt">{&page.text}</pre></details>})}</div>
                    <label class="checkbox-row" for="rag-index-consent"><input id="rag-index-consent" type="checkbox" checked={*index_consent} disabled={disabled} onchange={{let consent=index_consent.clone();Callback::from(move |event:Event|consent.set(event.target_unchecked_into::<HtmlInputElement>().checked()))}} />{"Confirm stocarea textului previzualizat în indexul privat."}</label>
                    <div class="chain-bar"><button id="rag-index" type="button" class="inline-action" disabled={disabled || !*index_consent} onclick={run.reform({let value=value.clone();move |_|Action::Index(value.clone())})}>{"Indexează textul extras"}</button>
                    <button type="button" class="inline-action" disabled={disabled} onclick={{let prepared=prepared.clone();let consent=index_consent.clone();Callback::from(move |_|{prepared.set(None);consent.set(false);})}}>{"Anulează"}</button></div>
                </div>
            }
            <div class="ai-fields">
                <h3>{"Caută în documentele indexate"}</h3>
                <label class="field-label" for="rag-filter">{"Document sursă"}</label>
                <select id="rag-filter" disabled={disabled} value={query.document.map_or_else(String::new,|id|id.to_string())} onchange={{let query=query.clone();let answer=answer.clone();Callback::from(move |event:Event|{let mut next=(*query).clone();next.document=Uuid::parse_str(&event.target_unchecked_into::<HtmlSelectElement>().value()).ok();next.clear_sources();query.set(next);answer.set(None);})}}>
                    <option value="">{"Toate documentele indexate"}</option>{for documents.iter().filter(|doc|doc.chunk_count.is_some()).map(|doc|html!{<option value={doc.id.to_string()} selected={query.document==Some(doc.id)}>{&doc.filename}</option>})}
                </select>
                <label class="field-label" for="rag-question">{"Întrebarea ta"}</label>
                <textarea id="rag-question" rows="3" disabled={disabled} value={query.question.clone()} oninput={{let query=query.clone();let answer=answer.clone();Callback::from(move |event:InputEvent|{let mut next=(*query).clone();next.question=event.target_unchecked_into::<HtmlTextAreaElement>().value();next.clear_sources();query.set(next);answer.set(None);})}} />
                <button id="rag-search" type="button" class="inline-action" disabled={!can_search} onclick={run.reform({let query=query.clone();move |_|Action::Search((*query).clone())})}>{"Caută fragmente"}</button>
                if query.searched && query.sources.is_empty() {<p id="rag-no-sources">{"Nu au fost găsite fragmente relevante."}</p>}
                if !query.sources.is_empty() {
                    <h3>{"Fragmente recuperate"}</h3>
                    <div id="rag-sources" class="download-list">{for query.sources.iter().map(|source|{let id=source.id;html!{
                        <article class="rag-source" key={id.to_string()}>
                            <label class="checkbox-row"><input type="checkbox" class="rag-source-check" checked={query.selected.contains(&id)} disabled={disabled} onchange={{let query=query.clone();let answer=answer.clone();Callback::from(move |event:Event|{let mut next=(*query).clone();if event.target_unchecked_into::<HtmlInputElement>().checked(){next.selected.insert(id);}else{next.selected.remove(&id);}next.consent=false;query.set(next);answer.set(None);})}} />{format!("{} · pagina {}",source.filename,source.page_number)}</label>
                            <pre class="rag-excerpt">{&source.excerpt}</pre>
                        </article>
                    }})}</div>
                    <p>{format!("{} / {} fragmente selectate · {} cereri AI disponibile astăzi. Provider: {} · {}.",query.selected.len(),current.max_sources,current.ai.remaining_requests,current.ai.provider_name,current.ai.model)}</p>
                    <p>{"Întrebarea, fragmentele bifate și un identificator pseudonim anti-abuz vor fi trimise providerului. OpenAI aplică propria "}<a href="https://developers.openai.com/api/docs/guides/your-data" target="_blank" rel="noopener noreferrer">{"politică de date"}</a>{"."}</p>
                    <label class="checkbox-row" for="rag-answer-consent"><input id="rag-answer-consent" type="checkbox" checked={query.consent} disabled={disabled} onchange={{let query=query.clone();Callback::from(move |event:Event|{let mut next=(*query).clone();next.consent=event.target_unchecked_into::<HtmlInputElement>().checked();query.set(next);})}}/>{"Confirm transferul întrebării și al fragmentelor selectate către providerul afișat."}</label>
                    <button type="button" id="rag-answer" class="inline-action" disabled={!can_answer} onclick={run.reform({let query=query.clone();move |_|Action::Answer((*query).clone())})}>{"Generează răspuns cu citări"}</button>
                }
                if let Some(response)=&*answer {
                    <div id="rag-answer-result" class="ai-output" role="status"><h3>{response.status.label()}</h3><pre class="rag-excerpt">{&response.answer}</pre>
                        if !response.citations.is_empty(){<h4>{"Surse citate"}</h4><div id="rag-citations" class="download-list">{for response.citations.iter().map(|citation|{let id=citation.source.document_id;html!{
                            <article class="rag-source" key={citation.label.clone()}><strong>{format!("[{}] {} · pagina {}",citation.label,citation.source.filename,citation.source.page_number)}</strong><pre class="rag-excerpt">{&citation.source.excerpt}</pre>
                                if let Some((link_id,url))=&*link && *link_id==id {<a class="inline-action" href={url.clone()} target="_blank" rel="noopener noreferrer" referrerpolicy="no-referrer">{"Descarcă PDF sursă (60 s)"}</a>}
                                <button type="button" class="inline-action" disabled={disabled} onclick={run.reform(move |_|Action::Download(id))}>{"Pregătește PDF sursă"}</button>
                            </article>
                        }})}</div>}
                    </div>
                }
                if disabled {<p role="status">{"Se procesează cererea…"}</p>}
                if let Some(message)=&*error {<p class="notice error" role="alert">{message}</p>}
                if let Some(message)=&*notice {<p class="notice" role="status">{message}</p>}
            </div>
        </section>
    }
}
