//! Dedicated UI panels for PDF rasterization (`PDF → PNG`), vector
//! annotations, interactive `AcroForm` filling, ISO 19005-2 PDF/A-2b conversion
//! and validation, live output PDF previewing, AES-256 encryption/decryption,
//! PKCS#7 signing, and X.509 signature verification. Strictly CSP-safe (zero
//! inline `style=` attributes).

use std::collections::BTreeMap;

use web_sys::{Event, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement, InputEvent};
use yew::prelude::*;

use crate::visual::{AnnotateCanvas, AnnotateToolMode, SignPreview};
use crate::worker::{
    AnnotationItem, FormFieldInfo, FormFieldType, PdfAValidationReport, PdfPermissions, PdfRect,
    SignatureVerificationReport,
};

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

#[derive(Properties, PartialEq)]
pub struct AnnotatePanelProps {
    pub page_number: u32,
    pub page_count: u32,
    pub media_box: PdfRect,
    pub mode: AnnotateToolMode,
    pub text_value: String,
    pub font_size: f32,
    pub stroke_width: f32,
    pub color_rgb: [f32; 3],
    pub annotations: Vec<AnnotationItem>,
    pub preview_image: Option<String>,
    pub disabled: bool,
    pub on_page: Callback<u32>,
    pub on_mode: Callback<AnnotateToolMode>,
    pub on_text: Callback<String>,
    pub on_font_size: Callback<f32>,
    pub on_stroke_width: Callback<f32>,
    pub on_color: Callback<[f32; 3]>,
    pub on_add: Callback<AnnotationItem>,
    pub on_undo: Callback<()>,
    pub on_clear: Callback<()>,
    pub on_remove: Callback<usize>,
}

#[function_component(AnnotatePanel)]
pub fn annotate_panel(props: &AnnotatePanelProps) -> Html {
    let page_limit = props.page_count.clamp(1, 200);
    let modes = [
        (AnnotateToolMode::Text, "Text Unicode"),
        (AnnotateToolMode::Highlight, "Highlight"),
        (AnnotateToolMode::Rectangle, "Dreptunghi"),
        (AnnotateToolMode::Freehand, "Desen / Semnătură"),
    ];
    let colors: [(&str, [f32; 3]); 5] = [
        ("Negru", [0.08, 0.08, 0.08]),
        ("Albastru", [0.08, 0.28, 0.72]),
        ("Roșu", [0.82, 0.14, 0.14]),
        ("Galben", [1.0, 0.93, 0.22]),
        ("Verde", [0.12, 0.56, 0.26]),
    ];

    html! {
        <div class="range-field">
            <div class="field-row">
                <span class="field-label">{"Instrument de adnotare"}</span>
                <div class="preset-row">
                    <button
                        type="button"
                        class="inline-action"
                        disabled={props.disabled || props.annotations.is_empty()}
                        onclick={{
                            let cb = props.on_undo.clone();
                            Callback::from(move |_| cb.emit(()))
                        }}
                    >
                        {"Undo"}
                    </button>
                    <button
                        type="button"
                        class="inline-action"
                        disabled={props.disabled || props.annotations.is_empty()}
                        onclick={{
                            let cb = props.on_clear.clone();
                            Callback::from(move |_| cb.emit(()))
                        }}
                    >
                        {"Șterge toate"}
                    </button>
                </div>
            </div>
            <div class="tool-mode-bar" role="group" aria-label="Mod adnotare">
                {modes.into_iter().map(|(mode, label)| {
                    let active = props.mode == mode;
                    let cb = props.on_mode.clone();
                    html! {
                        <button
                            type="button"
                            class={classes!("mode-chip", active.then_some("active"))}
                            disabled={props.disabled}
                            onclick={Callback::from(move |_| cb.emit(mode))}
                        >
                            {label}
                        </button>
                    }
                }).collect::<Html>()}
            </div>

            <div class="two-col-fields">
                <div class="range-field">
                    <label class="field-label" for="ann-page">{"Pagina activă"}</label>
                    <select
                        id="ann-page"
                        disabled={props.disabled}
                        onchange={{
                            let cb = props.on_page.clone();
                            Callback::from(move |e: Event| {
                                let v = e.target_unchecked_into::<HtmlSelectElement>().value();
                                cb.emit(v.parse::<u32>().unwrap_or(1));
                            })
                        }}
                    >
                        {(1..=page_limit).map(|num| html! {
                            <option value={num.to_string()} selected={num == props.page_number}>
                                {format!("Pagina {num}")}
                            </option>
                        }).collect::<Html>()}
                    </select>
                </div>
                <div class="range-field">
                    <span class="field-label">{"Culoare"}</span>
                    <div class="preset-row">
                        {colors.into_iter().map(|(label, rgb)| {
                            let active = (props.color_rgb[0] - rgb[0]).abs() < 0.02
                                && (props.color_rgb[1] - rgb[1]).abs() < 0.02
                                && (props.color_rgb[2] - rgb[2]).abs() < 0.02;
                            let cb = props.on_color.clone();
                            html! {
                                <button
                                    type="button"
                                    class={classes!("mode-chip", active.then_some("active"))}
                                    disabled={props.disabled}
                                    onclick={Callback::from(move |_| cb.emit(rgb))}
                                >
                                    {label}
                                </button>
                            }
                        }).collect::<Html>()}
                    </div>
                </div>
            </div>

            if props.mode == AnnotateToolMode::Text {
                <div class="two-col-fields">
                    <div class="range-field">
                        <label class="field-label" for="ann-text">{"Text de plasat (suportă diacritice)"}</label>
                        <input
                            id="ann-text"
                            type="text"
                            value={props.text_value.clone()}
                            disabled={props.disabled}
                            oninput={{
                                let cb = props.on_text.clone();
                                Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                            }}
                        />
                    </div>
                    <div class="range-field">
                        <label class="field-label" for="ann-font-size">{"Mărime text (pt)"}</label>
                        <select
                            id="ann-font-size"
                            disabled={props.disabled}
                            onchange={{
                                let cb = props.on_font_size.clone();
                                Callback::from(move |e: Event| {
                                    let v = e.target_unchecked_into::<HtmlSelectElement>().value();
                                    cb.emit(v.parse::<f32>().unwrap_or(14.0));
                                })
                            }}
                        >
                            {[10_u16, 12, 14, 18, 24, 32].into_iter().map(|sz| html! {
                                <option value={sz.to_string()} selected={(props.font_size - f32::from(sz)).abs() < 0.5}>
                                    {format!("{sz} pt")}
                                </option>
                            }).collect::<Html>()}
                        </select>
                    </div>
                </div>
            } else if matches!(props.mode, AnnotateToolMode::Rectangle | AnnotateToolMode::Freehand) {
                <div class="range-field">
                    <label class="field-label" for="ann-stroke">{"Grosime linie (pt)"}</label>
                    <select
                        id="ann-stroke"
                        disabled={props.disabled}
                        onchange={{
                            let cb = props.on_stroke_width.clone();
                            Callback::from(move |e: Event| {
                                let v = e.target_unchecked_into::<HtmlSelectElement>().value();
                                cb.emit(v.parse::<f32>().unwrap_or(2.0));
                            })
                        }}
                    >
                        {["1", "2", "3", "5"].into_iter().map(|w| {
                            let val = w.parse::<f32>().unwrap_or(2.0);
                            html! {
                                <option value={w} selected={(props.stroke_width - val).abs() < 0.2}>
                                    {format!("{w} pt")}
                                </option>
                            }
                        }).collect::<Html>()}
                    </select>
                </div>
            }

            <AnnotateCanvas
                page_number={props.page_number}
                media_box={props.media_box}
                mode={props.mode}
                text_value={props.text_value.clone()}
                font_size={props.font_size}
                stroke_width={props.stroke_width}
                color_rgb={props.color_rgb}
                annotations={props.annotations.clone()}
                preview_image={props.preview_image.clone()}
                disabled={props.disabled}
                on_add={props.on_add.clone()}
            />

            if !props.annotations.is_empty() {
                <ul class="queue-list">
                    {props.annotations.iter().enumerate().map(|(idx, item)| {
                        let cb = props.on_remove.clone();
                        let label = match item {
                            AnnotationItem::Text { page, text, .. } => format!("Pag. {page} · Text: „{text}”"),
                            AnnotationItem::Highlight { page, .. } => format!("Pag. {page} · Highlight"),
                            AnnotationItem::Rectangle { page, .. } => format!("Pag. {page} · Dreptunghi"),
                            AnnotationItem::Freehand { page, points, .. } => format!("Pag. {page} · Desen ({} pct)", points.len()),
                        };
                        html! {
                            <li class="queue-item">
                                <span class="queue-meta"><strong>{label}</strong></span>
                                <button type="button" class="icon-button" aria-label="Șterge adnotarea" disabled={props.disabled} onclick={Callback::from(move |_| cb.emit(idx))}>{"×"}</button>
                            </li>
                        }
                    }).collect::<Html>()}
                </ul>
            }
        </div>
    }
}

#[derive(Properties, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct FillFormPanelProps {
    pub fields: Vec<FormFieldInfo>,
    pub values: BTreeMap<String, String>,
    pub flatten: bool,
    pub loading: bool,
    pub has_file: bool,
    pub disabled: bool,
    pub on_change_value: Callback<(String, String)>,
    pub on_flatten: Callback<bool>,
}

#[function_component(FillFormPanel)]
pub fn fill_form_panel(props: &FillFormPanelProps) -> Html {
    html! {
        <div class="range-field">
            if props.loading {
                <div class="notice">{"Citesc câmpurile AcroForm din document…"}</div>
            } else if props.has_file && props.fields.is_empty() {
                <div class="notice">{"Acest PDF nu conține câmpuri de formular AcroForm interactive. Poți adăuga text direct pe pagină folosind instrumentul Adnotează."}</div>
            } else if !props.fields.is_empty() {
                <span class="field-label">{format!("Câmpuri detectate ({})", props.fields.len())}</span>
                <div class="form-fields-list">
                    {props.fields.iter().map(|field| {
                        let current_val = props
                            .values
                            .get(&field.name)
                            .cloned()
                            .unwrap_or_else(|| field.value.clone());
                        let label = field
                            .tooltip
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map_or_else(|| field.name.clone(), |tip| format!("{tip} ({})", field.name));
                        let name_key = field.name.clone();
                        let is_locked = props.disabled || field.read_only
                            || matches!(field.field_type, FormFieldType::Signature | FormFieldType::Other);
                        html! {
                            <div class="form-field-card">
                                <div class="field-row">
                                    <span class="field-label">{label}</span>
                                    if let Some(pg) = field.page_number {
                                        <small>{format!("Pag. {pg}")}</small>
                                    }
                                </div>
                                {match field.field_type {
                                    FormFieldType::Checkbox => {
                                        let checked = matches!(current_val.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on");
                                        let cb = props.on_change_value.clone();
                                        html! {
                                            <label class="checkbox-row">
                                                <input
                                                    type="checkbox"
                                                    checked={checked}
                                                    disabled={is_locked}
                                                    onchange={Callback::from(move |e: Event| {
                                                        let val = if e.target_unchecked_into::<HtmlInputElement>().checked() { "true" } else { "false" };
                                                        cb.emit((name_key.clone(), val.to_owned()));
                                                    })}
                                                />
                                                <span>{if checked { "Bifat" } else { "Nebifat" }}</span>
                                            </label>
                                        }
                                    }
                                    FormFieldType::Choice if !field.options.is_empty() => {
                                        let cb = props.on_change_value.clone();
                                        html! {
                                            <select
                                                disabled={is_locked}
                                                onchange={Callback::from(move |e: Event| {
                                                    let val = e.target_unchecked_into::<HtmlSelectElement>().value();
                                                    cb.emit((name_key.clone(), val));
                                                })}
                                            >
                                                <option value="" selected={current_val.is_empty()}>{"— Alege o opțiune —"}</option>
                                                {field.options.iter().map(|opt| html! {
                                                    <option value={opt.clone()} selected={*opt == current_val}>{opt}</option>
                                                }).collect::<Html>()}
                                            </select>
                                        }
                                    }
                                    FormFieldType::Text if field.multiline => {
                                        let cb = props.on_change_value.clone();
                                        html! {
                                            <textarea
                                                class="pem-textarea"
                                                value={current_val}
                                                disabled={is_locked}
                                                oninput={Callback::from(move |e: InputEvent| {
                                                    let val = e.target_unchecked_into::<HtmlTextAreaElement>().value();
                                                    cb.emit((name_key.clone(), val));
                                                })}
                                            />
                                        }
                                    }
                                    FormFieldType::Text | FormFieldType::Choice => {
                                        let cb = props.on_change_value.clone();
                                        html! {
                                            <div class="range-field">
                                                <input
                                                    type="text"
                                                    value={current_val}
                                                    disabled={is_locked}
                                                    oninput={Callback::from(move |e: InputEvent| {
                                                        let val = e.target_unchecked_into::<HtmlInputElement>().value();
                                                        cb.emit((name_key.clone(), val));
                                                    })}
                                                />
                                            </div>
                                        }
                                    }
                                    FormFieldType::Signature => html! { <small>{"Câmp de semnătură digitală (folosește instrumentul Semnează)."}</small> },
                                    FormFieldType::Other => html! { <small>{"Câmp ne-editabil / buton."}</small> },
                                }}
                            </div>
                        }
                    }).collect::<Html>()}
                </div>
                <label class="checkbox-row" for="form-flatten">
                    <input
                        id="form-flatten"
                        type="checkbox"
                        checked={props.flatten}
                        disabled={props.disabled}
                        onchange={{
                            let cb = props.on_flatten.clone();
                            Callback::from(move |e: Event| cb.emit(e.target_unchecked_into::<HtmlInputElement>().checked()))
                        }}
                    />
                    <span>{"Fixează câmpurile după completare (Flatten permanent)"}</span>
                </label>
            }
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct PdfAPanelProps {
    pub validate_only: bool,
    pub title: String,
    pub author: String,
    pub disabled: bool,
    pub on_validate_only: Callback<bool>,
    pub on_title: Callback<String>,
    pub on_author: Callback<String>,
}

#[function_component(PdfAPanel)]
pub fn pdfa_panel(props: &PdfAPanelProps) -> Html {
    html! {
        <div class="range-field">
            <div class="tool-mode-bar" role="group" aria-label="Mod PDF/A-2b">
                <button
                    type="button"
                    class={classes!("mode-chip", (!props.validate_only).then_some("active"))}
                    disabled={props.disabled}
                    onclick={{
                        let cb = props.on_validate_only.clone();
                        Callback::from(move |_| cb.emit(false))
                    }}
                >
                    {"Convertește în PDF/A-2b + raport"}
                </button>
                <button
                    type="button"
                    class={classes!("mode-chip", props.validate_only.then_some("active"))}
                    disabled={props.disabled}
                    onclick={{
                        let cb = props.on_validate_only.clone();
                        Callback::from(move |_| cb.emit(true))
                    }}
                >
                    {"Doar validează conformitatea"}
                </button>
            </div>
            if !props.validate_only {
                <div class="two-col-fields">
                    <div class="range-field">
                        <label class="field-label" for="pdfa-title">{"Titlu document XMP (opțional)"}</label>
                        <input
                            id="pdfa-title"
                            type="text"
                            value={props.title.clone()}
                            disabled={props.disabled}
                            placeholder="Păstrează titlul existent sau setează unul nou"
                            oninput={{
                                let cb = props.on_title.clone();
                                Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                            }}
                        />
                    </div>
                    <div class="range-field">
                        <label class="field-label" for="pdfa-author">{"Autor XMP (opțional)"}</label>
                        <input
                            id="pdfa-author"
                            type="text"
                            value={props.author.clone()}
                            disabled={props.disabled}
                            placeholder="Sincronizat în /Info și dc:creator"
                            oninput={{
                                let cb = props.on_author.clone();
                                Callback::from(move |e: InputEvent| cb.emit(e.target_unchecked_into::<HtmlInputElement>().value()))
                            }}
                        />
                    </div>
                </div>
            }
            <small>{"ISO 19005-2 (PDF/A-2b): integrează profil ICC sRGB (GTS_PDFA1), XMP necomprimat sincronizat, substituie fonturile standard Base-14 neîncorporate, elimină JavaScript/acțiuni automate și re-comprimă LZW → Flate. Fonturile custom neîncorporate sunt semnalate onest în raport."}</small>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct PdfAReportPanelProps {
    pub report: PdfAValidationReport,
    pub duration_ms: u64,
}

#[function_component(PdfAReportPanel)]
pub fn pdfa_report_panel(props: &PdfAReportPanelProps) -> Html {
    let report = &props.report;
    html! {
        <div class="results" aria-live="polite">
            <div class="results-header">
                <div>
                    <p class="step">{"02 / Conformitate ISO 19005-2"}</p>
                    <h2>{&report.summary}</h2>
                </div>
                <div class="perf-metrics">
                    <span class={classes!("verify-badge", if report.compliant { "ok" } else { "fail" })}>
                        {if report.compliant { "CONFORM PDF/A-2b" } else { "NECONFORM" }}
                    </span>
                    <span>{format!("{} ms", props.duration_ms)}</span>
                </div>
            </div>
            <div class="pdfa-checks">
                {report.checks.iter().map(|check| html! {
                    <div class="pdfa-check-row">
                        <div>
                            <strong>{&check.label}</strong>
                            <small>{&check.detail}</small>
                        </div>
                        <span class={classes!("verify-badge", if check.passed { "ok" } else { "fail" })}>
                            {if check.passed { "OK" } else { "EȘUAT" }}
                        </span>
                    </div>
                }).collect::<Html>()}
            </div>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct OutputPdfPreviewerProps {
    pub file_name: String,
    pub page_number: u32,
    pub page_count: u32,
    pub image_url: Option<String>,
    pub loading: bool,
    pub on_prev: Callback<()>,
    pub on_next: Callback<()>,
    pub on_close: Callback<()>,
}

#[function_component(OutputPdfPreviewer)]
pub fn output_pdf_previewer(props: &OutputPdfPreviewerProps) -> Html {
    html! {
        <div class="output-preview-box" aria-label="Previzualizare PDF rezultat">
            <div class="field-row">
                <span class="field-label">
                    {format!("Previzualizare: {} · Pag. {} / {}", props.file_name, props.page_number, props.page_count.max(1))}
                </span>
                <div class="preset-row">
                    <button
                        type="button"
                        class="inline-action"
                        disabled={props.loading || props.page_number <= 1}
                        onclick={{
                            let cb = props.on_prev.clone();
                            Callback::from(move |_| cb.emit(()))
                        }}
                    >
                        {"← Anterioară"}
                    </button>
                    <button
                        type="button"
                        class="inline-action"
                        disabled={props.loading || props.page_number >= props.page_count}
                        onclick={{
                            let cb = props.on_next.clone();
                            Callback::from(move |_| cb.emit(()))
                        }}
                    >
                        {"Următoare →"}
                    </button>
                    <button
                        type="button"
                        class="inline-action"
                        onclick={{
                            let cb = props.on_close.clone();
                            Callback::from(move |_| cb.emit(()))
                        }}
                    >
                        {"Închide"}
                    </button>
                </div>
            </div>
            if props.loading {
                <div class="notice">{"Randez pagina în worker (hayro)…"}</div>
            } else if let Some(url) = &props.image_url {
                <img
                    class="output-preview-img"
                    src={url.clone()}
                    alt={format!("Previzualizare {} pagina {}", props.file_name, props.page_number)}
                />
            }
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct ComparePanelProps {
    pub options: crate::worker::CompareOptions,
    pub disabled: bool,
    pub on_change: Callback<crate::worker::CompareOptions>,
}

#[function_component(ComparePanel)]
#[allow(clippy::float_cmp)]
pub fn compare_panel(props: &ComparePanelProps) -> Html {
    let options = props.options;
    let on_dpi = {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            if let Ok(dpi) = event
                .target_unchecked_into::<HtmlSelectElement>()
                .value()
                .parse()
            {
                cb.emit(crate::worker::CompareOptions { dpi, ..options });
            }
        })
    };
    let on_threshold = {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            if let Ok(threshold) = event
                .target_unchecked_into::<HtmlSelectElement>()
                .value()
                .parse()
            {
                cb.emit(crate::worker::CompareOptions {
                    threshold,
                    ..options
                });
            }
        })
    };
    html! {
        <>
            <div class="two-col-fields">
                <div class="range-field">
                    <label class="field-label" for="compare-dpi">{"Rezoluție comparație"}</label>
                    <select id="compare-dpi" disabled={props.disabled} onchange={on_dpi}>
                        {[(36_u16, "36 DPI"), (72, "72 DPI"), (108, "108 DPI"), (144, "144 DPI"), (200, "200 DPI")].into_iter().map(|(dpi, label)| html! {
                            <option value={dpi.to_string()} selected={f32::from(dpi) == options.dpi}>{label}</option>
                        }).collect::<Html>()}
                    </select>
                </div>
                <div class="range-field">
                    <label class="field-label" for="compare-threshold">{"Toleranță diferență RGB (0–64)"}</label>
                    <select id="compare-threshold" disabled={props.disabled} onchange={on_threshold}>
                        {[0_u8, 8, 16, 32, 64].into_iter().map(|threshold| html! {
                            <option value={threshold.to_string()} selected={threshold == options.threshold}>{threshold}</option>
                        }).collect::<Html>()}
                    </select>
                </div>
            </div>
            <p class="notice">{"Comparație vizuală pagină cu pagină (maximum 32). Roșu = conținut eliminat, albastru = conținut adăugat, magenta = culoare modificată. Rezoluția este limitată la 1600 px pe latură; raportul reflectă aspectul randat."}</p>
        </>
    }
}

#[derive(Properties, PartialEq)]
pub struct CompareReportPanelProps {
    pub report: crate::worker::CompareReport,
    pub names: [String; 2],
    pub duration_ms: u64,
}

#[function_component(CompareReportPanel)]
pub fn compare_report_panel(props: &CompareReportPanelProps) -> Html {
    let report = &props.report;
    html! {
        <div class="results" aria-live="polite">
            <div class="results-header">
                <div>
                    <h2>{if report.all_identical { "Documente identice vizual" } else { "Diferențe vizuale detectate" }}</h2>
                    <p>{format!("A · {} ({} pag.)", props.names[0], report.page_count_a)}</p>
                    <p>{format!("B · {} ({} pag.)", props.names[1], report.page_count_b)}</p>
                </div>
                <div class="perf-metrics">
                    <span>{format!("{}/{} pagini modificate", report.changed_pages, report.compared_pages)}</span>
                    <span>{format!("{:.3}% pixeli diferiți", report.overall_diff_percent)}</span>
                    <span>{format!("{} ms", props.duration_ms)}</span>
                </div>
            </div>
            <div class="pdfa-checks">
                {report.pages.iter().map(|page| html! {
                    <div class="pdfa-check-row">
                        <div>
                            <strong>{format!("Pagina {}", page.page_number)}</strong>
                            <small>{format!("{:.3}% · {} / {} pixeli · {}×{} px", page.diff_percent, page.changed_pixels, page.total_pixels, page.width, page.height)}</small>
                            if !page.present_in_first {
                                <small>{" · pagină adăugată"}</small>
                            } else if !page.present_in_second {
                                <small>{" · pagină eliminată"}</small>
                            } else if page.dimensions_changed {
                                <small>{" · dimensiuni modificate"}</small>
                            }
                        </div>
                        <span class={classes!("verify-badge", if page.identical { "ok" } else { "fail" })}>
                            {if page.identical { "IDENTICĂ" } else { "MODIFICATĂ" }}
                        </span>
                    </div>
                }).collect::<Html>()}
            </div>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct NupPanelProps {
    pub options: crate::worker::NupOptions,
    pub disabled: bool,
    pub on_change: Callback<crate::worker::NupOptions>,
}

#[function_component(NupPanel)]
#[allow(clippy::float_cmp)]
pub fn nup_panel(props: &NupPanelProps) -> Html {
    let options = props.options;
    let on_grid = {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            let value = event.target_unchecked_into::<HtmlSelectElement>().value();
            if let Some((columns, rows)) = value.split_once('x')
                && let (Ok(columns), Ok(rows)) = (columns.parse(), rows.parse())
            {
                cb.emit(crate::worker::NupOptions {
                    columns,
                    rows,
                    ..options
                });
            }
        })
    };
    let on_paper = {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            let value = event.target_unchecked_into::<HtmlSelectElement>().value();
            if let Some((width, height)) = value.split_once('x')
                && let (Ok(width), Ok(height)) = (width.parse(), height.parse())
            {
                cb.emit(crate::worker::NupOptions {
                    width,
                    height,
                    ..options
                });
            }
        })
    };
    let on_spacing = |is_margin: bool| {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            if let Ok(value) = event
                .target_unchecked_into::<HtmlSelectElement>()
                .value()
                .parse()
            {
                let mut next = options;
                if is_margin {
                    next.margin = value;
                } else {
                    next.gap = value;
                }
                cb.emit(next);
            }
        })
    };
    html! {
        <>
            <div class="two-col-fields">
                <div class="range-field">
                    <label class="field-label" for="nup-grid">{"Grilă · coloane × rânduri"}</label>
                    <select id="nup-grid" onchange={on_grid} disabled={props.disabled}>
                        {[(2_u8, 1_u8), (1, 2), (2, 2), (3, 2), (2, 3), (3, 3), (4, 4)].into_iter().map(|(columns, rows)| html! {
                            <option value={format!("{columns}x{rows}")} selected={columns == options.columns && rows == options.rows}>
                                {format!("{columns} × {rows} · {} pagini/foaie", columns * rows)}
                            </option>
                        }).collect::<Html>()}
                    </select>
                </div>
                <div class="range-field">
                    <label class="field-label" for="nup-paper">{"Format foaie"}</label>
                    <select id="nup-paper" onchange={on_paper} disabled={props.disabled}>
                        {[(842_u16, 595_u16, "A4 peisaj"), (595, 842, "A4 portret"), (792, 612, "Letter peisaj"), (612, 792, "Letter portret")].into_iter().map(|(width, height, label)| html! {
                            <option value={format!("{width}x{height}")} selected={f32::from(width) == options.width && f32::from(height) == options.height}>{label}</option>
                        }).collect::<Html>()}
                    </select>
                </div>
                <div class="range-field">
                    <label class="field-label" for="nup-margin">{"Margine (pt)"}</label>
                    <select id="nup-margin" onchange={on_spacing(true)} disabled={props.disabled}>
                        {[0_u16, 12, 18, 24, 36].into_iter().map(|value| html! {
                            <option value={value.to_string()} selected={f32::from(value) == options.margin}>{value}</option>
                        }).collect::<Html>()}
                    </select>
                </div>
                <div class="range-field">
                    <label class="field-label" for="nup-gap">{"Spațiu între pagini (pt)"}</label>
                    <select id="nup-gap" onchange={on_spacing(false)} disabled={props.disabled}>
                        {[0_u16, 6, 12, 18, 24].into_iter().map(|value| html! {
                            <option value={value.to_string()} selected={f32::from(value) == options.gap}>{value}</option>
                        }).collect::<Html>()}
                    </select>
                </div>
            </div>
            <div class="notice">{"Paginile sunt așezate de la stânga la dreapta și de sus în jos, cu text și grafică vectorială. Folosește Flatten înainte pentru a include câmpurile de formular. Adnotările PDF interactive, linkurile și semnele de carte sunt eliminate în rezultatul N-Up."}</div>
        </>
    }
}

#[derive(Properties, PartialEq)]
pub struct BookmarksPanelProps {
    pub text: String,
    pub page_count: Option<u32>,
    pub disabled: bool,
    pub on_change: Callback<String>,
}

#[function_component(BookmarksPanel)]
pub fn bookmarks_panel(props: &BookmarksPanelProps) -> Html {
    let on_input = {
        let cb = props.on_change.clone();
        Callback::from(move |event: InputEvent| {
            cb.emit(event.target_unchecked_into::<HtmlTextAreaElement>().value());
        })
    };
    html! {
        <div class="range-field">
            <label class="field-label" for="bookmark-entries">{"Semne de carte · nivel | pagină | titlu"}</label>
            <textarea id="bookmark-entries" class="pem-textarea" rows="8"
                value={props.text.clone()} oninput={on_input} disabled={props.disabled}
                placeholder={"0 | 1 | Introducere\n1 | 2 | Secțiunea 1\n0 | 4 | Anexe"} />
            if let Some(count) = props.page_count {
                <small>{format!("Pagini disponibile: 1–{count}.")}</small>
            }
            <small>{"Un semn pe linie, nivelul 0 pentru capitole și 1–8 pentru ierarhie. Lista înlocuiește semnele de carte existente. O listă goală le elimină din PDF-ul rezultat."}</small>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct OcrPanelProps {
    pub options: crate::worker::OcrOptions,
    pub disabled: bool,
    pub on_change: Callback<crate::worker::OcrOptions>,
}

#[function_component(OcrPanel)]
pub fn ocr_panel(props: &OcrPanelProps) -> Html {
    use crate::worker::{OcrLanguage, OcrOptions};
    let options = props.options;
    let change_language = {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            let language = match event
                .target_unchecked_into::<HtmlSelectElement>()
                .value()
                .as_str()
            {
                "eng" => OcrLanguage::Eng,
                "ron" => OcrLanguage::Ron,
                _ => OcrLanguage::RonEng,
            };
            cb.emit(OcrOptions {
                language,
                ..options
            });
        })
    };
    let change_dpi = {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            if let Ok(dpi) = event
                .target_unchecked_into::<HtmlSelectElement>()
                .value()
                .parse::<f32>()
            {
                cb.emit(OcrOptions { dpi, ..options });
            }
        })
    };
    let change_pdf = {
        let cb = props.on_change.clone();
        Callback::from(move |event: Event| {
            cb.emit(OcrOptions {
                searchable_pdf: event.target_unchecked_into::<HtmlInputElement>().checked(),
                ..options
            });
        })
    };
    html! {
        <>
            <div class="two-col-fields">
                <div class="range-field">
                    <label class="field-label" for="ocr-language">{"Limba documentului"}</label>
                    <select id="ocr-language" disabled={props.disabled} onchange={change_language}>
                        <option value="ron" selected={options.language == OcrLanguage::Ron}>{"Română"}</option>
                        <option value="ron_eng" selected={options.language == OcrLanguage::RonEng}>{"Română + engleză"}</option>
                        <option value="eng" selected={options.language == OcrLanguage::Eng}>{"Engleză"}</option>
                    </select>
                </div>
                <div class="range-field">
                    <label class="field-label" for="ocr-dpi">{"Rezoluție OCR"}</label>
                    <select id="ocr-dpi" disabled={props.disabled} onchange={change_dpi}>
                        <option value="144" selected={(options.dpi - 144.0).abs() < f32::EPSILON}>{"144 DPI · rapid"}</option>
                        <option value="200" selected={(options.dpi - 200.0).abs() < f32::EPSILON}>{"200 DPI · recomandat"}</option>
                        <option value="240" selected={(options.dpi - 240.0).abs() < f32::EPSILON}>{"240 DPI · text mic"}</option>
                    </select>
                </div>
            </div>
            <label class="checkbox-row" for="ocr-searchable">
                <input id="ocr-searchable" type="checkbox" checked={options.searchable_pdf} disabled={props.disabled} onchange={change_pdf} />
                <span>{"Creează și PDF cu strat de text selectabil"}</span>
            </label>
            <div class="notice">{"Recunoaștere locală Tesseract WASM. Modelele sunt descărcate de la același origin la prima utilizare. Alege limba documentului pentru recunoașterea diacriticelor. Maximum 12 pagini pe cerere și 2400 px pe latură. PDF-ul rezultat păstrează paginile originale și adaugă text invizibil pe paginile fără text extractibil."}</div>
        </>
    }
}

#[derive(Properties, PartialEq)]
pub struct OcrReportPanelProps {
    pub report: crate::worker::OcrReport,
    pub preview: String,
    pub duration_ms: u64,
}

#[function_component(OcrReportPanel)]
pub fn ocr_report_panel(props: &OcrReportPanelProps) -> Html {
    use crate::worker::OcrLayerStatus;
    html! {
        <div class="results" aria-live="polite">
            <div class="results-header">
                <h2>{"Rezultat OCR"}</h2>
                <div class="perf-metrics">
                    <span>{format!("{} pagini · {} ms", props.report.pages.len(), props.duration_ms)}</span>
                </div>
            </div>
            <div class="pdfa-checks">
                {props.report.pages.iter().map(|page| html! {
                    <div class="pdfa-check-row">
                        <div>
                            <strong>{format!("Pagina {}", page.page_number)}</strong>
                            <small>{format!("{} linii · scor OCR {:.0}/100", page.recognized_lines, page.confidence)}</small>
                        </div>
                        <small>{match page.layer {
                            OcrLayerStatus::Added => "Strat de text adăugat",
                            OcrLayerStatus::TextOnly => "Export text",
                            OcrLayerStatus::ExistingText => "Text existent păstrat",
                            OcrLayerStatus::UnreadableText => "Strat omis: textul existent nu a putut fi verificat",
                            OcrLayerStatus::Empty => "Fără text recunoscut",
                        }}</small>
                    </div>
                }).collect::<Html>()}
            </div>
            if props.report.replaced_characters > 0 {
                <p class="notice">{format!("{} caractere fără glif au fost înlocuite în stratul PDF. Fișierul TXT păstrează textul OCR.", props.report.replaced_characters)}</p>
            }
            <label class="field-label" for="ocr-preview">{"Previzualizare text OCR (max. 32 KiB)"}</label>
            <textarea id="ocr-preview" class="pem-textarea" rows="8" readonly=true value={props.preview.clone()} />
        </div>
    }
}
