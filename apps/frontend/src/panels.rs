//! Dedicated UI panels for PDF rasterization (`PDF → PNG`), AES-256
//! encryption, decryption, PKCS#7 digital signing, and X.509 signature
//! verification reports. Strictly CSP-safe (zero inline `style=` attributes).

use web_sys::{Event, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement, InputEvent};
use yew::prelude::*;

use crate::visual::SignPreview;
use crate::worker::{PdfPermissions, PdfRect, SignatureVerificationReport};

#[derive(Properties, PartialEq)]
pub struct RenderPagesPanelProps {
    pub dpi: String,
    pub transparent: bool,
    pub disabled: bool,
    pub on_dpi: Callback<String>,
    pub on_transparent: Callback<bool>,
}

#[function_component(RenderPagesPanel)]
pub fn render_pages_panel(props: &RenderPagesPanelProps) -> Html {
    let on_dpi = {
        let cb = props.on_dpi.clone();
        Callback::from(move |event: Event| {
            cb.emit(event.target_unchecked_into::<HtmlSelectElement>().value());
        })
    };
    let on_transparent = {
        let cb = props.on_transparent.clone();
        Callback::from(move |event: Event| {
            cb.emit(event.target_unchecked_into::<HtmlInputElement>().checked());
        })
    };
    html! {
        <div class="two-col-fields">
            <div class="range-field">
                <label class="field-label" for="render-dpi">{"Rezoluție export PNG (DPI)"}</label>
                <select id="render-dpi" disabled={props.disabled} onchange={on_dpi}>
                    <option value="72" selected={props.dpi == "72"}>{"72 DPI · Rapid / ecran (1×)"}</option>
                    <option value="144" selected={props.dpi == "144"}>{"144 DPI · Clar / Retina (2×)"}</option>
                    <option value="200" selected={props.dpi == "200"}>{"200 DPI · Documente / print"}</option>
                    <option value="300" selected={props.dpi == "300"}>{"300 DPI · Înaltă rezoluție (max 4096 px)"}</option>
                </select>
                <small>{"Randat 100% local în Rust pur (hayro), maxim 64 pagini per cerere."}</small>
            </div>
            <div class="range-field">
                <span class="field-label">{"Fundal pagină"}</span>
                <label class="checkbox-row" for="render-transparent">
                    <input
                        id="render-transparent"
                        type="checkbox"
                        checked={props.transparent}
                        disabled={props.disabled}
                        onchange={on_transparent}
                    />
                    <span>{"Fundal transparent (alpha PNG în loc de hârtie albă)"}</span>
                </label>
            </div>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct EncryptPanelProps {
    pub user_password: String,
    pub owner_password: String,
    pub permissions: PdfPermissions,
    pub disabled: bool,
    pub on_user_password: Callback<String>,
    pub on_owner_password: Callback<String>,
    pub on_permissions: Callback<PdfPermissions>,
}

#[function_component(EncryptPanel)]
pub fn encrypt_panel(props: &EncryptPanelProps) -> Html {
    let perms = props.permissions;
    let toggle = |update: fn(&mut PdfPermissions, bool)| {
        let cb = props.on_permissions.clone();
        Callback::from(move |event: Event| {
            let mut next = perms;
            update(
                &mut next,
                event.target_unchecked_into::<HtmlInputElement>().checked(),
            );
            cb.emit(next);
        })
    };

    html! {
        <div class="range-field">
            <div class="two-col-fields">
                <div class="range-field">
                    <label class="field-label" for="enc-user-pass">{"Parolă deschidere (User)"}</label>
                    <input
                        id="enc-user-pass"
                        type="password"
                        autocomplete="new-password"
                        value={props.user_password.clone()}
                        disabled={props.disabled}
                        placeholder="Parolă pentru deschiderea PDF-ului"
                        oninput={{
                            let cb = props.on_user_password.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                        }}
                    />
                </div>
                <div class="range-field">
                    <label class="field-label" for="enc-owner-pass">{"Parolă proprietar (opțional)"}</label>
                    <input
                        id="enc-owner-pass"
                        type="password"
                        autocomplete="new-password"
                        value={props.owner_password.clone()}
                        disabled={props.disabled}
                        placeholder="Gol = folosește parola User"
                        oninput={{
                            let cb = props.on_owner_password.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                        }}
                    />
                </div>
            </div>
            <span class="field-label">{"Permisiuni PDF (AES-256 · ISO 32000-2 V5/R6)"}</span>
            <div class="perm-grid">
                <label class="checkbox-row">
                    <input type="checkbox" checked={perms.allow_print} disabled={props.disabled} onchange={toggle(|p, v| p.allow_print = v)} />
                    <span>{"Permite tipărire"}</span>
                </label>
                <label class="checkbox-row">
                    <input type="checkbox" checked={perms.allow_high_quality_print} disabled={props.disabled} onchange={toggle(|p, v| p.allow_high_quality_print = v)} />
                    <span>{"Tipărire calitate înaltă"}</span>
                </label>
                <label class="checkbox-row">
                    <input type="checkbox" checked={perms.allow_copy} disabled={props.disabled} onchange={toggle(|p, v| p.allow_copy = v)} />
                    <span>{"Copiere text și imagini"}</span>
                </label>
                <label class="checkbox-row">
                    <input type="checkbox" checked={perms.allow_modify} disabled={props.disabled} onchange={toggle(|p, v| p.allow_modify = v)} />
                    <span>{"Modificare conținut"}</span>
                </label>
                <label class="checkbox-row">
                    <input type="checkbox" checked={perms.allow_annotate} disabled={props.disabled} onchange={toggle(|p, v| p.allow_annotate = v)} />
                    <span>{"Adnotări și comentarii"}</span>
                </label>
                <label class="checkbox-row">
                    <input type="checkbox" checked={perms.allow_fill_forms} disabled={props.disabled} onchange={toggle(|p, v| p.allow_fill_forms = v)} />
                    <span>{"Completare formulare"}</span>
                </label>
                <label class="checkbox-row">
                    <input type="checkbox" checked={perms.allow_assemble} disabled={props.disabled} onchange={toggle(|p, v| p.allow_assemble = v)} />
                    <span>{"Asamblare / rotire pagini"}</span>
                </label>
            </div>
            <small>{"Criptează local cu AES-256 (cheie aleatorie CSPRNG). Parolele nu părăsesc browserul."}</small>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct DecryptPanelProps {
    pub password: String,
    pub disabled: bool,
    pub on_password: Callback<String>,
}

#[function_component(DecryptPanel)]
pub fn decrypt_panel(props: &DecryptPanelProps) -> Html {
    html! {
        <div class="range-field">
            <label class="field-label" for="dec-password">{"Parola documentului PDF"}</label>
            <input
                id="dec-password"
                type="password"
                autocomplete="current-password"
                value={props.password.clone()}
                disabled={props.disabled}
                placeholder="Introdu parola User sau Owner (lasă gol pentru PDF cu restricții fără parolă User)"
                oninput={{
                    let cb = props.on_password.clone();
                    Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                }}
            />
            <small>{"Suportă decriptare RC4-40/128, AES-128 și AES-256. După deblocare poți trimite PDF-ul direct în orice altă unealtă."}</small>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct SignPanelProps {
    pub signer_name: String,
    pub organization: String,
    pub reason: String,
    pub location: String,
    pub private_key_pem: String,
    pub certificate_pem: String,
    pub visible_stamp: bool,
    pub stamp_page: u32,
    pub page_count: u32,
    pub stamp_box_text: String,
    pub parsed_stamp_rect: Option<PdfRect>,
    pub media_box: PdfRect,
    pub preview_image: Option<String>,
    pub disabled: bool,
    pub on_signer_name: Callback<String>,
    pub on_organization: Callback<String>,
    pub on_reason: Callback<String>,
    pub on_location: Callback<String>,
    pub on_private_key_pem: Callback<String>,
    pub on_certificate_pem: Callback<String>,
    pub on_visible_stamp: Callback<bool>,
    pub on_stamp_page: Callback<u32>,
    pub on_stamp_box_text: Callback<String>,
}

#[function_component(SignPanel)]
pub fn sign_panel(props: &SignPanelProps) -> Html {
    let page_limit = props.page_count.clamp(1, 200);
    html! {
        <div class="range-field">
            <div class="two-col-fields">
                <div class="range-field">
                    <label class="field-label" for="sign-name">{"Nume semnatar"}</label>
                    <input id="sign-name" type="text" value={props.signer_name.clone()} disabled={props.disabled}
                        placeholder="Ex: Ștefan Popescu"
                        oninput={{
                            let cb = props.on_signer_name.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                        }} />
                </div>
                <div class="range-field">
                    <label class="field-label" for="sign-org">{"Organizație (opțional)"}</label>
                    <input id="sign-org" type="text" value={props.organization.clone()} disabled={props.disabled}
                        placeholder="Ex: Firma Mea SRL"
                        oninput={{
                            let cb = props.on_organization.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                        }} />
                </div>
                <div class="range-field">
                    <label class="field-label" for="sign-reason">{"Motiv (opțional)"}</label>
                    <input id="sign-reason" type="text" value={props.reason.clone()} disabled={props.disabled}
                        placeholder="Ex: Aprobat conform originalului"
                        oninput={{
                            let cb = props.on_reason.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                        }} />
                </div>
                <div class="range-field">
                    <label class="field-label" for="sign-location">{"Locație (opțional)"}</label>
                    <input id="sign-location" type="text" value={props.location.clone()} disabled={props.disabled}
                        placeholder="Ex: București"
                        oninput={{
                            let cb = props.on_location.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                        }} />
                </div>
            </div>

            <div class="range-field">
                <label class="checkbox-row" for="sign-visible">
                    <input
                        id="sign-visible"
                        type="checkbox"
                        checked={props.visible_stamp}
                        disabled={props.disabled}
                        onchange={{
                            let cb = props.on_visible_stamp.clone();
                            Callback::from(move |e: Event| cb.emit(e.target_unchecked_into::<HtmlInputElement>().checked()))
                        }}
                    />
                    <span>{"Adaugă ștampilă vizuală Unicode pe pagină"}</span>
                </label>
            </div>

            if props.visible_stamp {
                <div class="two-col-fields">
                    <div class="range-field">
                        <label class="field-label" for="sign-page">{"Pagina ștampilei"}</label>
                        <select
                            id="sign-page"
                            disabled={props.disabled}
                            onchange={{
                                let cb = props.on_stamp_page.clone();
                                Callback::from(move |e: Event| {
                                    let val = e.target_unchecked_into::<HtmlSelectElement>().value();
                                    cb.emit(val.parse::<u32>().unwrap_or(1));
                                })
                            }}
                        >
                            {(1..=page_limit).map(|num| html! {
                                <option value={num.to_string()} selected={num == props.stamp_page}>
                                    {format!("Pagina {num}")}
                                </option>
                            }).collect::<Html>()}
                        </select>
                    </div>
                    <div class="range-field">
                        <label class="field-label" for="sign-rect">{"Poziție ștampilă (l, b, r, t)"}</label>
                        <input
                            id="sign-rect"
                            type="text"
                            value={props.stamp_box_text.clone()}
                            disabled={props.disabled}
                            oninput={{
                                let cb = props.on_stamp_box_text.clone();
                                Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                            }}
                        />
                    </div>
                </div>
                <SignPreview
                    page_number={props.stamp_page}
                    media_box={props.media_box}
                    stamp_rect={props.parsed_stamp_rect}
                    signer_name={props.signer_name.clone()}
                    preview_image={props.preview_image.clone()}
                    disabled={props.disabled}
                    on_change={{
                        let cb = props.on_stamp_box_text.clone();
                        Callback::from(move |rect: PdfRect| {
                            cb.emit(format!(
                                "{:.0}, {:.0}, {:.0}, {:.0}",
                                rect.left, rect.bottom, rect.right, rect.top
                            ));
                        })
                    }}
                />
            }

            <details class="range-field">
                <summary class="field-label">{"Cheie privată & certificat PEM propriu (opțional — gol = auto-semnat ECDSA P-256)"}</summary>
                <div class="range-field">
                    <label class="field-label" for="sign-key-pem">{"Cheie privată PEM (PKCS#8 / SEC1 ECDSA P-256 sau RSA)"}</label>
                    <textarea
                        id="sign-key-pem"
                        class="pem-textarea"
                        value={props.private_key_pem.clone()}
                        disabled={props.disabled}
                        placeholder="-----BEGIN PRIVATE KEY-----"
                        oninput={{
                            let cb = props.on_private_key_pem.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlTextAreaElement>().value()))
                        }}
                    />
                </div>
                <div class="range-field">
                    <label class="field-label" for="sign-cert-pem">{"Certificat X.509 PEM (+ lanț intermediar opțional)"}</label>
                    <textarea
                        id="sign-cert-pem"
                        class="pem-textarea"
                        value={props.certificate_pem.clone()}
                        disabled={props.disabled}
                        placeholder="-----BEGIN CERTIFICATE-----"
                        oninput={{
                            let cb = props.on_certificate_pem.clone();
                            Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlTextAreaElement>().value()))
                        }}
                    />
                </div>
            </details>
            <small>{"Scrie update incremental conform ISO 32000-1 (/ByteRange + PKCS#7 adbe.pkcs7.detached) fără a invalida semnăturile anterioare. Fără certificat CA extern, certificatul generat local este auto-semnat și oferit separat ca .pem."}</small>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct VerifyInputPanelProps {
    pub trusted_roots_pem: String,
    pub disabled: bool,
    pub on_trusted_roots: Callback<String>,
}

#[function_component(VerifyInputPanel)]
pub fn verify_input_panel(props: &VerifyInputPanelProps) -> Html {
    html! {
        <div class="range-field">
            <label class="field-label" for="verify-roots">{"Certificate CA rădăcină de încredere PEM (opțional)"}</label>
            <textarea
                id="verify-roots"
                class="pem-textarea"
                value={props.trusted_roots_pem.clone()}
                disabled={props.disabled}
                placeholder="Opțional: lipește aici unul sau mai multe certificate PEM CA rădăcină pentru validarea lanțului de încredere"
                oninput={{
                    let cb = props.on_trusted_roots.clone();
                    Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlTextAreaElement>().value()))
                }}
            />
            <small>{"Verifică integritatea criptografică /ByteRange + CMS (ECDSA P-256 și RSA SHA-256/384/512) și lanțul X.509. Încrederea CA este marcată ca validată exclusiv față de certificatele rădăcină furnizate mai sus."}</small>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct VerifyReportPanelProps {
    pub report: SignatureVerificationReport,
    pub duration_ms: u64,
}

#[function_component(VerifyReportPanel)]
pub fn verify_report_panel(props: &VerifyReportPanelProps) -> Html {
    let report = &props.report;
    html! {
        <div class="results" aria-live="polite">
            <div class="results-header">
                <div>
                    <p class="step">{"02 / Raport criptografic"}</p>
                    <h2>
                        {if report.signature_count == 0 {
                            "Documentul nu conține semnături digitale".to_owned()
                        } else if report.all_intact {
                            format!("{} semnătură(i) intactă(e) criptografic", report.signature_count)
                        } else {
                            format!("{} semnătură(i) găsită(e) — probleme de integritate", report.signature_count)
                        }}
                    </h2>
                </div>
                <div class="perf-metrics">
                    <span>{format!("Verificat local în {} ms", props.duration_ms)}</span>
                </div>
            </div>
            <div class="verify-report">
                {report.signatures.iter().map(|sig| {
                    let intact = sig.byte_range_valid && sig.integrity_valid;
                    html! {
                        <article class={classes!("verify-card", if intact { "valid" } else { "invalid" })}>
                            <strong>
                                {sig.claimed_name.as_deref().unwrap_or(&sig.field_name)}
                                {format!(" ({})", sig.field_name)}
                            </strong>
                            <div class="verify-badges">
                                <span class={classes!("verify-badge", if intact { "ok" } else { "fail" })}>
                                    {if intact { "Integritate validă" } else { "Integritate compromisă" }}
                                </span>
                                <span class={classes!("verify-badge", if sig.covers_whole_document { "ok" } else { "warn" })}>
                                    {if sig.covers_whole_document { "Acoperă tot documentul" } else { "Modificat incremental ulterior" }}
                                </span>
                                <span class={classes!("verify-badge", if sig.trusted_by_root { "ok" } else if sig.chain_valid { "warn" } else { "fail" })}>
                                    {if sig.trusted_by_root {
                                        "Lanț confirmat de CA rădăcină"
                                    } else if sig.chain_valid {
                                        "Lanț intern valid (fără CA rădăcină de încredere)"
                                    } else {
                                        "Lanț X.509 incomplet"
                                    }}
                                </span>
                            </div>
                            <div class="verify-meta">
                                <span>{format!("Algoritm: {}", sig.algorithm)}</span>
                                if let Some(sub) = &sig.sub_filter {
                                    <span>{format!("SubFilter: {sub}")}</span>
                                }
                                if let Some(time) = &sig.signing_time {
                                    <span>{format!("Data semnării: {time}")}</span>
                                }
                                if let Some(reason) = &sig.reason {
                                    <span>{format!("Motiv: {reason}")}</span>
                                }
                                if let Some(loc) = &sig.location {
                                    <span>{format!("Locație: {loc}")}</span>
                                }
                                if let Some(cert) = &sig.certificate {
                                    <span>{format!("Subiect X.509: {}", cert.subject)}</span>
                                    <span>{format!("Emitent X.509: {}", cert.issuer)}</span>
                                    <span>{format!("Valabilitate: {} → {}", cert.not_before, cert.not_after)}</span>
                                    <span>{format!("Amprentă SHA-256: {}", cert.sha256_fingerprint)}</span>
                                }
                                if sig.chain_subjects.len() > 1 {
                                    <span>{format!("Lanț certificate: {}", sig.chain_subjects.join(" → "))}</span>
                                }
                                {sig.notes.iter().map(|note| html! { <span>{format!("• {note}")}</span> }).collect::<Html>()}
                            </div>
                        </article>
                    }
                }).collect::<Html>()}
            </div>
        </div>
    }
}
