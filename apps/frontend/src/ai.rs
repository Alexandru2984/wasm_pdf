use gloo::net::http::Request;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{File, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement, InputEvent};
use yew::prelude::*;

use crate::auth::{AuthSession, parse_success};

const API: &str = "/api/v1/ai";
const MAX_LOCAL_PREVIEW_BYTES: f64 = 2_097_152.0;

#[derive(Clone, Deserialize, PartialEq)]
struct Settings {
    provider: String,
    provider_name: String,
    model: String,
    max_context_bytes: usize,
    max_prompt_bytes: usize,
    max_total_bytes: usize,
    max_history_turns: usize,
    max_output_tokens: u32,
    daily_account_requests: u32,
    remaining_requests: u32,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Chat,
    Summarize,
    Rephrase,
}

impl Mode {
    const fn value(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Summarize => "summarize",
            Self::Rephrase => "rephrase",
        }
    }
}

#[derive(Clone, PartialEq, Serialize)]
struct Turn {
    question: String,
    answer: String,
}

#[derive(Clone, Default, PartialEq)]
struct Draft {
    mode: Mode,
    text: String,
    prompt: String,
    history: Vec<Turn>,
    consent: bool,
}

impl Draft {
    fn current_history(&self) -> &[Turn] {
        if self.mode == Mode::Chat {
            &self.history
        } else {
            &[]
        }
    }

    fn total_bytes(&self) -> usize {
        self.text.len()
            + self.prompt.len()
            + self
                .current_history()
                .iter()
                .map(|turn| turn.question.len() + turn.answer.len())
                .sum::<usize>()
    }

    fn valid(&self, settings: &Settings) -> bool {
        self.text.len() <= settings.max_context_bytes
            && self.prompt.len() <= settings.max_prompt_bytes
            && self.total_bytes() <= settings.max_total_bytes
            && self.current_history().len() <= settings.max_history_turns
            && if self.mode == Mode::Chat {
                !self.prompt.trim().is_empty()
            } else {
                !self.text.trim().is_empty()
            }
    }
}

#[derive(Clone, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum OutputStatus {
    Complete,
    Incomplete,
    Refused,
}

impl OutputStatus {
    const fn label(&self) -> &'static str {
        match self {
            Self::Complete => "Răspuns final",
            Self::Incomplete => "Răspuns incomplet",
            Self::Refused => "Cerere refuzată de provider",
        }
    }
}

#[derive(Clone, Deserialize, PartialEq)]
struct Usage {
    input_tokens: u32,
    output_tokens: u32,
}

#[derive(Clone, Deserialize, PartialEq)]
struct Output {
    status: OutputStatus,
    text: String,
    usage: Option<Usage>,
}

#[derive(Properties, PartialEq)]
pub struct AiProps {
    pub session: AuthSession,
    pub text_results: Vec<File>,
}

enum Edit {
    Mode(Mode),
    Text(String),
    Prompt(String),
    Consent(bool),
    ClearHistory,
    RemoveOldest,
}

async fn fetch_settings(token: &str) -> Result<Option<Settings>, String> {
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

async fn send_request(token: &str, settings: &Settings, draft: &Draft) -> Result<Output, String> {
    let body = serde_json::json!({"provider":settings.provider,"model":settings.model,"consent":draft.consent,"operation":draft.mode,"text":draft.text,"prompt":draft.prompt,"history":draft.current_history()});
    let response = Request::post(&format!("{API}/generate"))
        .header("Authorization", &format!("Bearer {token}"))
        .header("Idempotency-Key", &Uuid::new_v4().to_string())
        .json(&body)
        .map_err(|error| error.to_string())?
        .send()
        .await
        .map_err(|error| error.to_string())?;
    parse_success(response).await
}

#[function_component(AiPanel)]
pub fn ai_panel(props: &AiProps) -> Html {
    let settings = use_state(|| None::<Settings>);
    let draft = use_state(Draft::default);
    let result = use_state(|| None::<(Mode, Output)>);
    let error = use_state(|| None::<String>);
    let busy = use_state(|| false);
    let context = use_node_ref();
    let edit = {
        let draft = draft.clone();
        let result = result.clone();
        Callback::from(move |action: Edit| {
            let mut next = (*draft).clone();
            next.consent = false;
            match action {
                Edit::Mode(mode) => next.mode = mode,
                Edit::Text(text) => next.text = text,
                Edit::Prompt(prompt) => next.prompt = prompt,
                Edit::Consent(confirmed) => next.consent = confirmed,
                Edit::ClearHistory => {
                    next.history.clear();
                    if result.as_ref().is_some_and(|(mode, _)| *mode == Mode::Chat) {
                        result.set(None);
                    }
                }
                Edit::RemoveOldest => {
                    if !next.history.is_empty() {
                        next.history.remove(0);
                    }
                    if next.history.is_empty()
                        && result.as_ref().is_some_and(|(mode, _)| *mode == Mode::Chat)
                    {
                        result.set(None);
                    }
                }
            }
            draft.set(next);
        })
    };
    let refresh = {
        let token = props.session.access_token.clone();
        let settings = settings.clone();
        let error = error.clone();
        let busy = busy.clone();
        let edit = edit.clone();
        Callback::from(move |()| {
            let token = token.clone();
            let settings = settings.clone();
            let error = error.clone();
            let busy = busy.clone();
            edit.emit(Edit::Consent(false));
            busy.set(true);
            error.set(None);
            spawn_local(async move {
                match fetch_settings(&token).await {
                    Ok(current) => settings.set(current),
                    Err(message) => error.set(Some(message)),
                }
                busy.set(false);
            });
        })
    };
    {
        let refresh = refresh.clone();
        use_effect_with((), move |()| {
            refresh.emit(());
            || ()
        });
    }
    let load_text = {
        let draft = draft.clone();
        let error = error.clone();
        let busy = busy.clone();
        Callback::from(move |file: File| {
            if file.size() > MAX_LOCAL_PREVIEW_BYTES {
                error.set(Some("Fișierul TXT este prea mare pentru previzualizare. Deschide-l local și copiază fragmentul dorit.".to_owned()));
                return;
            }
            let draft = draft.clone();
            let error = error.clone();
            let busy = busy.clone();
            busy.set(true);
            error.set(None);
            spawn_local(async move {
                match JsFuture::from(file.text())
                    .await
                    .ok()
                    .and_then(|value| value.as_string())
                {
                    Some(text) => {
                        let mut next = (*draft).clone();
                        next.text = text;
                        next.consent = false;
                        draft.set(next);
                    }
                    None => error.set(Some("Textul local nu a putut fi citit.".to_owned())),
                }
                busy.set(false);
            });
        })
    };
    let use_selection = {
        let context = context.clone();
        let edit = edit.clone();
        Callback::from(move |_| {
            if let Some(area) = context.cast::<HtmlTextAreaElement>()
                && let (Ok(Some(start)), Ok(Some(end))) =
                    (area.selection_start(), area.selection_end())
                && end > start
            {
                let selected: Vec<u16> = area
                    .value()
                    .encode_utf16()
                    .skip(start as usize)
                    .take((end - start) as usize)
                    .collect();
                edit.emit(Edit::Text(String::from_utf16_lossy(&selected)));
            }
        })
    };
    let send = {
        let token = props.session.access_token.clone();
        let settings = settings.clone();
        let draft = draft.clone();
        let busy = busy.clone();
        let error = error.clone();
        let result = result.clone();
        Callback::from(move |_| {
            let Some(current) = (*settings).clone() else {
                return;
            };
            if *busy || !draft.consent || !draft.valid(&current) || current.remaining_requests == 0
            {
                return;
            }
            let confirmed = (*draft).clone();
            let mut next = confirmed.clone();
            next.consent = false;
            draft.set(next);
            let token = token.clone();
            let settings = settings.clone();
            let draft = draft.clone();
            let busy = busy.clone();
            let error = error.clone();
            let result = result.clone();
            busy.set(true);
            error.set(None);
            result.set(None);
            spawn_local(async move {
                match send_request(&token, &current, &confirmed).await {
                    Ok(output) => {
                        if confirmed.mode == Mode::Chat && !output.text.is_empty() {
                            let mut next = confirmed.clone();
                            next.consent = false;
                            next.history.push(Turn {
                                question: next.prompt.clone(),
                                answer: output.text.clone(),
                            });
                            next.prompt.clear();
                            draft.set(next);
                        }
                        result.set(Some((confirmed.mode, output)));
                    }
                    Err(message) => error.set(Some(message)),
                }
                if let Ok(updated) = fetch_settings(&token).await {
                    settings.set(updated);
                }
                busy.set(false);
            });
        })
    };
    let Some(current) = &*settings else {
        return if let Some(message) = &*error {
            html! { <section class="account-panel"><p class="notice error" role="alert">{message}</p><button class="inline-action" onclick={refresh.reform(|_| ())}>{"Reîncearcă integrarea AI"}</button></section> }
        } else {
            Html::default()
        };
    };
    let can_send =
        !*busy && draft.consent && draft.valid(current) && current.remaining_requests > 0;
    html! {
        <section class="account-panel ai-panel" id="ai-panel" aria-labelledby="ai-title">
            <div class="section-heading compact-heading">
                <h2 id="ai-title">{"Asistent AI pentru text"}</h2>
                <button type="button" class="inline-action" disabled={*busy} onclick={refresh.reform(|_| ())}>{"Actualizează disponibilitatea"}</button>
            </div>
            <p>{format!("Provider: {} · Model: {} · {} / {} cereri disponibile astăzi (UTC)", current.provider_name, current.model, current.remaining_requests, current.daily_account_requests)}</p>
            <div class="ai-fields">
                <label class="field-label" for="ai-mode">{"Operație"}</label>
                <select id="ai-mode" value={draft.mode.value()} disabled={*busy} onchange={edit.reform(|event: Event| {
                    let value = event.target_unchecked_into::<HtmlSelectElement>().value();
                    Edit::Mode(match value.as_str() { "summarize" => Mode::Summarize, "rephrase" => Mode::Rephrase, _ => Mode::Chat })
                })}>
                    <option value="chat">{"Chat cu textul"}</option><option value="summarize">{"Rezumă"}</option><option value="rephrase">{"Reformulează"}</option>
                </select>
                if !props.text_results.is_empty() {
                    <div class="chain-bar">
                        <span>{"Încarcă text din rezultatul local"}</span>
                        {for props.text_results.iter().map(|file| { let file = file.clone(); let name = file.name(); html! {
                            <button type="button" class="inline-action ai-load-text" disabled={*busy} onclick={load_text.reform(move |_| file.clone())}>{name}</button>
                        }})}
                    </div>
                }
                <label class="field-label" for="ai-context">{"Text de analizat / fragment PDF"}</label>
                <textarea id="ai-context" ref={context} rows="8" disabled={*busy} value={draft.text.clone()} placeholder="Lipește textul sau încarcă un rezultat Extract Text/OCR." oninput={edit.reform(|event: InputEvent| Edit::Text(event.target_unchecked_into::<HtmlTextAreaElement>().value()))} />
                <div class="chain-bar">
                    <small>{format!("{} / {} octeți de context", draft.text.len(), current.max_context_bytes)}</small>
                    <button id="ai-use-selection" type="button" class="inline-action" disabled={*busy || draft.text.is_empty()} onclick={use_selection}>{"Păstrează numai selecția"}</button>
                </div>
                <label class="field-label" for="ai-prompt">{if draft.mode == Mode::Chat { "Întrebarea ta" } else { "Preferințe opționale de limbă, stil sau format" }}</label>
                <textarea id="ai-prompt" rows="3" disabled={*busy} value={draft.prompt.clone()} oninput={edit.reform(|event: InputEvent| Edit::Prompt(event.target_unchecked_into::<HtmlTextAreaElement>().value()))} />
                if draft.mode == Mode::Chat && !draft.history.is_empty() {
                    <h3>{"Conversația locală"}</h3>
                    <div class="ai-conversation" id="ai-conversation">
                        {for draft.history.iter().map(|turn| html! { <article class="ai-turn"><strong>{"Tu"}</strong><p>{&turn.question}</p><strong>{&current.provider_name}</strong><p>{&turn.answer}</p></article> })}
                    </div>
                    <div class="chain-bar">
                        <button type="button" id="ai-remove-oldest" class="inline-action" disabled={*busy} onclick={edit.reform(|_| Edit::RemoveOldest)}>{"Elimină cel mai vechi schimb"}</button>
                        <button type="button" id="ai-clear-chat" class="inline-action" disabled={*busy} onclick={edit.reform(|_| Edit::ClearHistory)}>{"Șterge conversația locală"}</button>
                    </div>
                }
                <small>{format!("Transfer text: {} / {} octeți. Output limitat la {} tokeni.", draft.total_bytes(), current.max_total_bytes, current.max_output_tokens)}</small>
                if !draft.valid(current) { <small class="ai-limit">{"Verifică lungimea textului, întrebarea și limita istoricului înainte de trimitere."}</small> }
                <p>{"Documentul PDF rămâne local. La trimitere, providerul primește textul și cererea afișate, istoricul conversației în modul Chat și un identificator pseudonim anti-abuz. Aplicația nu păstrează răspunsul pe server. OpenAI poate păstra conținut în loguri pentru monitorizarea abuzului, conform "}<a href="https://developers.openai.com/api/docs/guides/your-data" target="_blank" rel="noopener noreferrer">{"politicii sale de date"}</a>{"."}</p>
                <label class="checkbox-row" for="ai-consent">
                    <input id="ai-consent" type="checkbox" checked={draft.consent} disabled={*busy} onchange={edit.reform(|event: Event| Edit::Consent(event.target_unchecked_into::<HtmlInputElement>().checked()))} />
                    {format!("Confirm transferul datelor afișate către {} ({}) pentru această cerere.", current.provider_name, current.model)}
                </label>
                <button type="button" id="ai-send" class="inline-action" disabled={!can_send} onclick={send}>{"Trimite cererea AI"}</button>
                if *busy { <p role="status">{"Se procesează cererea…"}</p> }
                if let Some(message) = &*error { <p class="notice error" role="alert">{message}</p> }
                if let Some((mode, output)) = &*result {
                    <div id="ai-result" role="status" class="ai-output">
                        <h3>{output.status.label()}</h3>
                        if *mode != Mode::Chat { <textarea id="ai-output-text" rows="8" readonly={true} value={output.text.clone()} /> }
                        else if output.text.is_empty() { <p>{"Providerul nu a returnat text vizibil în limita de output."}</p> }
                        if let Some(usage) = &output.usage { <small>{format!("Tokeni raportați de provider: {} input · {} output", usage.input_tokens, usage.output_tokens)}</small> }
                    </div>
                }
            </div>
        </section>
    }
}
