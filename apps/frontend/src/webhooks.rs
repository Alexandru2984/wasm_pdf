use gloo::net::http::Request;
use serde::Deserialize;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlInputElement, InputEvent};
use yew::prelude::*;

use crate::auth::{AuthSession, authorized_empty, authorized_get, parse_success};

const API: &str = "/api/v1/webhooks";

#[derive(Clone, Deserialize, PartialEq)]
struct Subscription {
    id: Uuid,
    target_url: String,
}

#[derive(Clone, Deserialize, PartialEq)]
struct Settings {
    allowed_origins: Vec<String>,
    subscription: Option<Subscription>,
}

#[derive(Clone, Deserialize, PartialEq)]
struct Delivery {
    id: Uuid,
    event_type: String,
    status: String,
    attempts: u32,
    last_status: Option<u16>,
    last_error: Option<String>,
    created_at: String,
}

#[derive(Deserialize)]
struct Created {
    subscription: Subscription,
    signing_secret: String,
}

#[derive(Deserialize)]
struct Queued {
    event_id: Uuid,
}

#[derive(Properties, PartialEq)]
pub struct WebhookProps {
    pub session: AuthSession,
}

enum Action {
    Refresh,
    Create(String, Uuid),
    Test(Uuid, Uuid),
    Delete(Uuid),
}

fn status_label(status: &str) -> &str {
    match status {
        "queued" => "În așteptare",
        "processing" => "În curs",
        "sent" => "Livrat",
        "dead" => "Eșuat definitiv",
        _ => status,
    }
}

#[function_component(WebhookPanel)]
pub fn webhook_panel(props: &WebhookProps) -> Html {
    let settings = use_state(|| None::<Settings>);
    let deliveries = use_state(Vec::<Delivery>::new);
    let target = use_state(String::new);
    let secret = use_state(|| None::<(Uuid, String)>);
    let notice = use_state(|| None::<String>);
    let error = use_state(|| None::<String>);
    let busy = use_state(|| false);
    let creation = use_mut_ref(|| (String::new(), Uuid::new_v4()));
    let test_key = use_mut_ref(Uuid::new_v4);
    let run = {
        let token = props.session.access_token.clone();
        let settings = settings.clone();
        let deliveries = deliveries.clone();
        let secret = secret.clone();
        let notice = notice.clone();
        let error = error.clone();
        let busy = busy.clone();
        let creation = creation.clone();
        let test_key = test_key.clone();
        Callback::from(move |action: Action| {
            let token = token.clone();
            let settings = settings.clone();
            let deliveries = deliveries.clone();
            let secret = secret.clone();
            let notice = notice.clone();
            let error = error.clone();
            let busy = busy.clone();
            let creation = creation.clone();
            let test_key = test_key.clone();
            busy.set(true);
            notice.set(None);
            error.set(None);
            spawn_local(async move {
                let result = async {
                    let authorization = format!("Bearer {token}");
                    match action {
                        Action::Refresh => {}
                        Action::Create(url, key) => {
                            let response = Request::post(API)
                                .header("Authorization", &authorization)
                                .header("Idempotency-Key", &key.to_string())
                                .json(&serde_json::json!({"target_url": url}))
                                .map_err(|e| e.to_string())?
                                .send()
                                .await
                                .map_err(|e| e.to_string())?;
                            let created: Created = parse_success(response).await?;
                            secret.set(Some((created.subscription.id, created.signing_secret)));
                            notice.set(Some(
                                "Webhook activat. Copiază secretul pentru receptor.".to_owned(),
                            ));
                        }
                        Action::Test(id, key) => {
                            let response = Request::post(&format!("{API}/{id}/test"))
                                .header("Authorization", &authorization)
                                .header("Idempotency-Key", &key.to_string())
                                .send()
                                .await
                                .map_err(|e| e.to_string())?;
                            let queued: Queued = parse_success(response).await?;
                            *test_key.borrow_mut() = Uuid::new_v4();
                            notice.set(Some(format!(
                                "Eveniment de test programat ({})",
                                queued.event_id
                            )));
                        }
                        Action::Delete(id) => {
                            authorized_empty("DELETE", &format!("{API}/{id}"), &token).await?;
                            secret.set(None);
                            *creation.borrow_mut() = (String::new(), Uuid::new_v4());
                            *test_key.borrow_mut() = Uuid::new_v4();
                            notice.set(Some(
                                "Webhook dezactivat. Livrările în așteptare au fost anulate."
                                    .to_owned(),
                            ));
                        }
                    }
                    let response = Request::get(API)
                        .header("Authorization", &authorization)
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if response.status() == 404 {
                        settings.set(None);
                        deliveries.set(Vec::new());
                        secret.set(None);
                        return Ok(());
                    }
                    let current: Settings = parse_success(response).await?;
                    if current.subscription.is_some() {
                        deliveries.set(authorized_get(&format!("{API}/deliveries"), &token).await?);
                    } else {
                        deliveries.set(Vec::new());
                        secret.set(None);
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
            html! { <section class="account-panel"><p class="notice error" role="alert">{message}</p><button class="inline-action" onclick={run.reform(|_| Action::Refresh)}>{"Reîncearcă integrarea webhook"}</button></section> }
        } else {
            Html::default()
        };
    };
    html! {
        <section class="account-panel" id="webhook-panel" aria-labelledby="webhook-title">
            <div class="section-heading compact-heading">
                <h2 id="webhook-title">{"Webhook privat"}</h2>
                <button type="button" class="inline-action" disabled={*busy} onclick={run.reform(|_| Action::Refresh)}>{"Actualizează livrările"}</button>
            </div>
            if let Some(subscription) = &current.subscription {
                <p>{"Destinație activă "}<code>{&subscription.target_url}</code></p>
                if let Some((id, value)) = &*secret && subscription.id == *id {
                    <div class="notice">
                        <label class="field-label" for="webhook-secret">{"Secret HMAC-SHA256. Copiază-l acum pentru receptor."}</label>
                        <input id="webhook-secret" type="text" readonly={true} value={value.clone()} autocomplete="off" />
                    </div>
                }
                <div class="chain-bar">
                    <button id="webhook-test" type="button" class="inline-action" disabled={*busy} onclick={{
                        let run = run.clone(); let key = test_key.clone(); let id = subscription.id;
                        Callback::from(move |_| run.emit(Action::Test(id, *key.borrow())))
                    }}>{"Trimite eveniment de test"}</button>
                    <button id="webhook-delete" type="button" class="inline-action" disabled={*busy} onclick={run.reform({let id=subscription.id; move |_| Action::Delete(id)})}>{"Dezactivează webhook-ul"}</button>
                </div>
                <h3>{"Livrări recente"}</h3>
                if deliveries.is_empty() { <p>{"Nu există încă livrări."}</p> }
                <div class="download-list" id="webhook-deliveries">
                    {for deliveries.iter().map(|delivery| html! {
                        <div class="chain-bar" key={delivery.id.to_string()}>
                            <code>{&delivery.event_type}</code>
                            <span>{format!("{} · {}/6 încercări", status_label(&delivery.status), delivery.attempts)}</span>
                            if let Some(status) = delivery.last_status { <small>{format!("HTTP {status}")}</small> }
                            if let Some(error) = &delivery.last_error { <small>{error}</small> }
                            <small>{delivery.created_at.replace('T', " ").trim_end_matches('Z').to_owned()}{" UTC"}</small>
                        </div>
                    })}
                </div>
            } else {
                <p>{"Activează trimiterea evenimentelor pdf.saved, pdf.deleted și webhook.test către receptorul ales. Livrările conțin doar ID-ul evenimentului, momentul și ID-ul PDF-ului, cu semnătură HMAC-SHA256."}</p>
                <p>{format!("Origini autorizate: {}", current.allowed_origins.join(", "))}</p>
                <label class="field-label" for="webhook-url">{"URL-ul receptorului"}</label>
                <input id="webhook-url" type="url" maxlength="2048" disabled={*busy} value={(*target).clone()} placeholder="https://hooks.example.com/pdf" oninput={{
                    let target = target.clone(); Callback::from(move |event: InputEvent| target.set(event.target_unchecked_into::<HtmlInputElement>().value()))
                }} />
                <button id="webhook-create" type="button" class="inline-action" disabled={*busy || target.trim().is_empty()} onclick={{
                    let run = run.clone(); let target = target.clone(); let creation = creation.clone();
                    Callback::from(move |_| {
                        let url = target.trim().to_owned();
                        let mut pending = creation.borrow_mut();
                        if pending.0 != url { *pending = (url.clone(), Uuid::new_v4()); }
                        run.emit(Action::Create(url, pending.1));
                    })
                }}>{"Activează webhook-ul"}</button>
            }
            if *busy { <p role="status">{"Se procesează cererea…"}</p> }
            if let Some(message) = &*notice { <p class="notice" role="status">{message}</p> }
            if let Some(message) = &*error { <p class="notice error" role="alert">{message}</p> }
        </section>
    }
}
