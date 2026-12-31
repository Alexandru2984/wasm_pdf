use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use gloo::net::http::{Request, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::File;
use yew::prelude::*;

use crate::{auth::AuthSession, format_bytes};

const API: &str = "/api/v1/storage";

#[derive(Clone, Deserialize, PartialEq)]
struct Settings {
    enabled: bool,
    provider: String,
    retention_days: u32,
    max_file_bytes: u32,
    max_account_bytes: u64,
    max_objects: u32,
}

#[derive(Clone, Deserialize, PartialEq)]
struct StoredObject {
    id: Uuid,
    filename: String,
    size_bytes: u64,
    expires_at: String,
}

#[derive(Deserialize)]
struct SignedDownload {
    url: String,
}

#[derive(Properties, PartialEq)]
pub struct HistoryProps {
    pub session: AuthSession,
    pub results: Vec<File>,
    #[prop_or_default]
    pub on_changed: Callback<()>,
}

enum Action {
    Refresh,
    Preference(bool),
    Save(File),
    Delete(Uuid),
    Download(Uuid),
}

async fn checked(response: Response) -> Result<Response, String> {
    if response.ok() {
        return Ok(response);
    }
    let status = response.status();
    let body = response.json::<serde_json::Value>().await.ok();
    Err(body
        .as_ref()
        .and_then(|b| b.pointer("/error/message"))
        .and_then(serde_json::Value::as_str)
        .map_or_else(
            || format!("Cererea a eșuat (HTTP {status})."),
            str::to_owned,
        ))
}

async fn perform(
    action: Action,
    token: &str,
) -> Result<(Option<String>, Option<(Uuid, String)>), String> {
    let authorization = format!("Bearer {token}");
    let notice = match action {
        Action::Refresh => None,
        Action::Preference(enabled) => {
            let response = Request::put(&format!("{API}/settings"))
                .header("Authorization", &authorization)
                .json(&serde_json::json!({"enabled": enabled}))
                .map_err(|e| e.to_string())?
                .send()
                .await
                .map_err(|e| e.to_string())?;
            checked(response).await?;
            Some(
                if enabled {
                    "Istoricul privat a fost activat."
                } else {
                    "Istoricul a fost dezactivat. Ștergerea fișierelor a fost programată."
                }
                .to_owned(),
            )
        }
        Action::Save(file) => {
            let buffer = JsFuture::from(file.array_buffer())
                .await
                .map_err(|_| "PDF-ul nu a putut fi citit.".to_owned())?;
            let digest = hex::encode(Sha256::digest(js_sys::Uint8Array::new(&buffer).to_vec()));
            let response = Request::post(&format!("{API}/objects"))
                .header("Authorization", &authorization)
                .header("Content-Type", "application/pdf")
                .header("X-PDF-Filename", &URL_SAFE_NO_PAD.encode(file.name()))
                .header("X-PDF-Sha256", &digest)
                .body(file)
                .map_err(|e| e.to_string())?
                .send()
                .await
                .map_err(|e| e.to_string())?;
            checked(response).await?;
            Some("PDF salvat în istoricul privat.".to_owned())
        }
        Action::Delete(id) => {
            let response = Request::delete(&format!("{API}/objects/{id}"))
                .header("Authorization", &authorization)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let response = checked(response).await?;
            Some(
                if response.status() == 204 {
                    "PDF șters."
                } else {
                    "Ștergerea este în curs și va fi reîncercată automat."
                }
                .to_owned(),
            )
        }
        Action::Download(id) => {
            let response = Request::get(&format!("{API}/objects/{id}/download"))
                .header("Authorization", &authorization)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let signed: SignedDownload = checked(response)
                .await?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            return Ok((None, Some((id, signed.url))));
        }
    };
    Ok((notice, None))
}

#[function_component(PrivateHistory)]
pub fn private_history(props: &HistoryProps) -> Html {
    let settings = use_state(|| None::<Settings>);
    let objects = use_state(Vec::<StoredObject>::new);
    let busy = use_state(|| false);
    let error = use_state(|| None::<String>);
    let notice = use_state(|| None::<String>);
    let signed = use_state(|| None::<(Uuid, String)>);
    let run = {
        let settings = settings.clone();
        let objects = objects.clone();
        let busy = busy.clone();
        let error = error.clone();
        let notice = notice.clone();
        let signed = signed.clone();
        let token = props.session.access_token.clone();
        let on_changed = props.on_changed.clone();
        Callback::from(move |action: Action| {
            let settings = settings.clone();
            let objects = objects.clone();
            let busy = busy.clone();
            let error = error.clone();
            let notice = notice.clone();
            let signed = signed.clone();
            let token = token.clone();
            let on_changed = on_changed.clone();
            busy.set(true);
            error.set(None);
            notice.set(None);
            signed.set(None);
            spawn_local(async move {
                let result = async {
                    let (message, link) = perform(action, &token).await?;
                    if let Some(link) = link {
                        signed.set(Some(link));
                        return Ok(());
                    }
                    if message.is_some() {
                        on_changed.emit(());
                    }
                    notice.set(message);
                    let authorization = format!("Bearer {token}");
                    let response = Request::get(&format!("{API}/settings"))
                        .header("Authorization", &authorization)
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if response.status() == 404 {
                        settings.set(None);
                        objects.set(Vec::new());
                        return Ok(());
                    }
                    let current: Settings = checked(response)
                        .await?
                        .json()
                        .await
                        .map_err(|e| e.to_string())?;
                    if current.enabled {
                        let response = Request::get(&format!("{API}/objects"))
                            .header("Authorization", &authorization)
                            .send()
                            .await
                            .map_err(|e| e.to_string())?;
                        objects.set(
                            checked(response)
                                .await?
                                .json()
                                .await
                                .map_err(|e| e.to_string())?,
                        );
                    } else {
                        objects.set(Vec::new());
                    }
                    settings.set(Some(current));
                    Ok::<(), String>(())
                }
                .await;
                if let Err(message) = result {
                    error.set(Some(message));
                }
                busy.set(false);
            });
        })
    };
    {
        let run = run.clone();
        use_effect_with((), move |()| {
            run.emit(Action::Refresh);
            || ()
        });
    }
    let Some(current) = &*settings else {
        return if let Some(message) = &*error {
            html! { <section class="account-panel"><p class="notice error" role="alert">{message}</p><button class="inline-action" onclick={run.reform(|_| Action::Refresh)}>{"Reîncearcă istoricul privat"}</button></section> }
        } else {
            Html::default()
        };
    };
    let used: u64 = objects.iter().map(|object| object.size_bytes).sum();
    let enabled = current.enabled;
    html! {
        <section class="account-panel" aria-labelledby="history-title" id="private-history">
            <div class="section-heading compact-heading">
                <h2 id="history-title">{"Istoric privat"}</h2>
                <button type="button" class="inline-action" disabled={*busy} onclick={run.reform(|_| Action::Refresh)}>{"Actualizează"}</button>
            </div>
            <p>{format!("Provider: {}. PDF-urile salvate explicit sunt păstrate {} zile și apoi șterse automat. Limite: {} per fișier, {} și {} fișiere per cont.", current.provider, current.retention_days, format_bytes(u64::from(current.max_file_bytes)), format_bytes(current.max_account_bytes), current.max_objects)}</p>
            <button type="button" id="history-toggle" class="inline-action" disabled={*busy} onclick={run.reform(move |_| Action::Preference(!enabled))}>
                {if enabled { "Dezactivează și șterge istoricul" } else { "Activează istoricul privat" }}
            </button>
            if enabled {
                <p>{format!("{} fișiere disponibile · {}", objects.len(), format_bytes(used))}</p>
                if !props.results.is_empty() {
                    <h3>{"Salvează rezultate PDF"}</h3>
                    <div class="download-list">
                        {for props.results.iter().map(|file| {
                            let source = file.clone();
                            let too_large = file.size() > f64::from(current.max_file_bytes);
                            html! { <div class="chain-bar">
                                <span>{file.name()}</span>
                                <button type="button" class="inline-action history-save" disabled={*busy || too_large} onclick={run.reform(move |_| Action::Save(source.clone()))}>{if too_large { "Depășește limita" } else { "Salvează în istoric" }}</button>
                            </div> }
                        })}
                    </div>
                }
                <h3>{"Fișiere salvate"}</h3>
                if objects.is_empty() { <p>{"Istoricul este gol."}</p> }
                <div class="download-list">
                    {for objects.iter().map(|object| {
                        let id = object.id;
                        html! { <div class="chain-bar" key={id.to_string()}>
                            <span>{&object.filename}{" · "}{format_bytes(object.size_bytes)}</span>
                            <small>{format!("Expiră {} UTC", object.expires_at.replace('T', " ").trim_end_matches('Z'))}</small>
                            if let Some((link_id, url)) = &*signed && *link_id == id {
                                <a class="inline-action" href={url.clone()} target="_blank" rel="noopener noreferrer" referrerpolicy="no-referrer">{"Descarcă (link valabil 60 s)"}</a>
                            }
                            <button type="button" class="inline-action" disabled={*busy} onclick={run.reform(move |_| Action::Download(id))}>{"Pregătește descărcarea"}</button>
                            <button type="button" class="inline-action" disabled={*busy} onclick={run.reform(move |_| Action::Delete(id))}>{"Șterge"}</button>
                        </div> }
                    })}
                </div>
            }
            if *busy { <p role="status">{"Se procesează cererea…"}</p> }
            if let Some(message) = &*error { <p class="notice error" role="alert">{message}</p> }
            if let Some(message) = &*notice { <p class="notice" role="status">{message}</p> }
        </section>
    }
}
