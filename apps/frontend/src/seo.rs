use wasm_bindgen::JsValue;

use crate::worker::Operation;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToolSeo {
    pub operation: Operation,
    pub path: &'static str,
    pub nav_label: &'static str,
    pub option_label: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub action_label: &'static str,
}

pub const TOOLS: [ToolSeo; 27] = [
    ToolSeo {
        operation: Operation::Merge,
        path: "/merge",
        nav_label: "Merge",
        option_label: "Merge — combină PDF-uri",
        title: "Unește PDF local în browser · PDF Editor Rust/WASM",
        description: "Combină mai multe fișiere PDF direct în browser cu Rust și WebAssembly. Zero upload pe server, procesare instantanee în Web Worker.",
        action_label: "Unește documentele",
    },
    ToolSeo {
        operation: Operation::Split,
        path: "/split",
        nav_label: "Split",
        option_label: "Split — extrage intervale",
        title: "Separă PDF pe intervale de pagini · PDF Editor Rust/WASM",
        description: "Extrage intervale de pagini dintr-un PDF local în browser prin WebAssembly, fără să încarci documentul pe vreun server.",
        action_label: "Separă documentul",
    },
    ToolSeo {
        operation: Operation::Compress,
        path: "/compress",
        nav_label: "Compress",
        option_label: "Compress — optimizează dimensiunea",
        title: "Comprimă și curăță metadate PDF local · PDF Editor Rust/WASM",
        description: "Optimizează stream-urile PDF și elimină opțional metadatele sensibile direct în browser cu Rust/WASM, fără upload.",
        action_label: "Optimizează PDF-ul",
    },
    ToolSeo {
        operation: Operation::DeletePages,
        path: "/delete-pages",
        nav_label: "Șterge pagini",
        option_label: "Delete Pages — elimină pagini",
        title: "Șterge pagini din PDF local · PDF Editor Rust/WASM",
        description: "Elimină rapid pagini sau intervale dintr-un document PDF direct în browser, complet privat prin WebAssembly.",
        action_label: "Elimină paginile",
    },
    ToolSeo {
        operation: Operation::ImagesToPdf,
        path: "/images-to-pdf",
        nav_label: "Imagini → PDF",
        option_label: "Imagini → PDF — JPEG și PNG",
        title: "Convertește imagini JPG și PNG în PDF local · PDF Editor Rust/WASM",
        description: "Transformă fotografii JPEG (fără recodare) și imagini PNG cu transparență într-un PDF A4/Letter direct în browser, fără upload.",
        action_label: "Creează PDF din imagini",
    },
    ToolSeo {
        operation: Operation::PageNumbers,
        path: "/page-numbers",
        nav_label: "Numerotare",
        option_label: "Page Numbers — numerotează pagini",
        title: "Numerotează pagini PDF cu șablon Unicode · PDF Editor Rust/WASM",
        description: "Adaugă numere de pagină personalizate (inclusiv diacritice românești) în orice colț al paginii PDF, procesat local în browser.",
        action_label: "Adaugă numerotare",
    },
    ToolSeo {
        operation: Operation::UpdateMetadata,
        path: "/metadata",
        nav_label: "Metadate",
        option_label: "Metadata — editează titlu și autor",
        title: "Editează sau șterge metadate PDF local · PDF Editor Rust/WASM",
        description: "Vizualizează și modifică Titlu, Autor, Subiect, Cuvinte cheie, Creator și elimină XMP din PDF direct în browser prin WASM.",
        action_label: "Salvează metadatele",
    },
    ToolSeo {
        operation: Operation::Rotate,
        path: "/rotate",
        nav_label: "Rotate",
        option_label: "Rotate — rotește pagini",
        title: "Rotește pagini PDF la 90°, 180°, 270° · PDF Editor Rust/WASM",
        description: "Rotește paginile selectate sau întregul PDF direct în browser, păstrând conținutul intact, fără upload extern.",
        action_label: "Rotește paginile",
    },
    ToolSeo {
        operation: Operation::Reorder,
        path: "/reorder",
        nav_label: "Reorder",
        option_label: "Reorder — reordonează pagini",
        title: "Reordonează pagini PDF vizual · PDF Editor Rust/WASM",
        description: "Rearanjează paginile unui PDF vizual și fără pierderi, procesat local în browser prin Rust și WebAssembly.",
        action_label: "Reordonează documentul",
    },
    ToolSeo {
        operation: Operation::Crop,
        path: "/crop",
        nav_label: "Crop",
        option_label: "Crop — decupează pagini",
        title: "Decupează pagini PDF (CropBox) · PDF Editor Rust/WASM",
        description: "Aplică un CropBox precis cu previzualizare live în puncte PDF pe paginile selectate, direct în browser prin WebAssembly.",
        action_label: "Decupează paginile",
    },
    ToolSeo {
        operation: Operation::Watermark,
        path: "/watermark",
        nav_label: "Watermark",
        option_label: "Watermark — text Unicode / ASCII",
        title: "Adaugă watermark Unicode pe PDF local · PDF Editor Rust/WASM",
        description: "Inserează watermark text cu diacritice românești, font TrueType subset embedded, rotație și opacitate configurabile local în browser.",
        action_label: "Aplică watermark",
    },
    ToolSeo {
        operation: Operation::Annotate,
        path: "/annotate",
        nav_label: "Adnotează",
        option_label: "Adnotează PDF — text, highlight, desen",
        title: "Adnotează PDF vizual cu text, highlight și desen · PDF Editor Rust/WASM",
        description: "Adaugă text Unicode, marcaje highlight transparente, dreptunghiuri și semnătură olografă desenată direct pe paginile PDF, local în browser.",
        action_label: "Salvează adnotările",
    },
    ToolSeo {
        operation: Operation::FillForm,
        path: "/fill-form",
        nav_label: "Formulare",
        option_label: "Completează formulare — AcroForm interactiv",
        title: "Completează formulare PDF AcroForm local · PDF Editor Rust/WASM",
        description: "Detectează și completează câmpuri text, bifări și liste din formulare PDF AcroForm cu diacritice românești și flatten opțional, fără upload.",
        action_label: "Salvează formularul",
    },
    ToolSeo {
        operation: Operation::ExtractText,
        path: "/extract-text",
        nav_label: "Extract Text",
        option_label: "Extract Text — exportă text",
        title: "Extrage text din PDF în UTF-8 · PDF Editor Rust/WASM",
        description: "Exportă textul existent din paginile selectate ale unui PDF într-un fișier UTF-8, procesat exclusiv local în browser.",
        action_label: "Extrage textul",
    },
    ToolSeo {
        operation: Operation::ExtractImages,
        path: "/extract-images",
        nav_label: "Extrage imagini",
        option_label: "Extract Images — exportă JPG și PNG",
        title: "Extrage imagini JPG și PNG din PDF local · PDF Editor Rust/WASM",
        description: "Exportă imaginile încorporate JPEG (fără pierderi) și PNG (cu transparență SMask) dintr-un PDF direct în browser, fără upload.",
        action_label: "Extrage imaginile",
    },
    ToolSeo {
        operation: Operation::RenderPages,
        path: "/pdf-to-images",
        nav_label: "PDF → PNG",
        option_label: "PDF → Imagini PNG — randare locală",
        title: "Convertește pagini PDF în imagini PNG local · PDF Editor Rust/WASM",
        description: "Randează pagini PDF în imagini PNG de până la 300 DPI direct în browser cu motorul Rust pur hayro și export rapid ZIP, fără upload.",
        action_label: "Randează paginile PNG",
    },
    ToolSeo {
        operation: Operation::Redact,
        path: "/redact",
        nav_label: "Redact",
        option_label: "Redact — șterge conținut sensibil",
        title: "Redactează permanent zone din PDF local · PDF Editor Rust/WASM",
        description: "Elimină real textul, imaginile și adnotările din zonele selectate ale PDF-ului direct în browser prin WebAssembly, fără upload.",
        action_label: "Redactează permanent",
    },
    ToolSeo {
        operation: Operation::Encrypt,
        path: "/encrypt",
        nav_label: "Protejează",
        option_label: "Protejează PDF — criptare AES-256",
        title: "Protejează PDF cu parolă AES-256 local · PDF Editor Rust/WASM",
        description: "Criptează documente PDF cu parolă și permisiuni granulare AES-256 (ISO 32000-2 V5/R6) local în browser, fără ca parola să părăsească dispozitivul.",
        action_label: "Criptează PDF (AES-256)",
    },
    ToolSeo {
        operation: Operation::Decrypt,
        path: "/decrypt",
        nav_label: "Deblochează",
        option_label: "Deblochează PDF — elimină parola",
        title: "Deblochează PDF protejat cu parolă local · PDF Editor Rust/WASM",
        description: "Elimină protecția cu parolă din documente PDF criptate RC4, AES-128 sau AES-256 local în browser prin WebAssembly, fără upload.",
        action_label: "Deblochează PDF-ul",
    },
    ToolSeo {
        operation: Operation::Sign,
        path: "/sign",
        nav_label: "Semnează",
        option_label: "Semnează PDF — PKCS#7 (ECDSA / RSA)",
        title: "Semnează digital PDF cu PKCS#7 local · PDF Editor Rust/WASM",
        description: "Aplică semnătură digitală PKCS#7 detached (ECDSA P-256 sau RSA) cu update incremental și ștampilă vizuală Unicode direct în browser.",
        action_label: "Semnează documentul",
    },
    ToolSeo {
        operation: Operation::VerifySignatures,
        path: "/verify",
        nav_label: "Verifică",
        option_label: "Verifică semnături — integritate & X.509",
        title: "Verifică semnături digitale și lanț X.509 PDF · PDF Editor Rust/WASM",
        description: "Verifică local integritatea criptografică /ByteRange, semnătura PKCS#7 (ECDSA/RSA) și lanțul de certificate X.509 dintr-un PDF, fără upload.",
        action_label: "Verifică semnăturile",
    },
    ToolSeo {
        operation: Operation::PdfA,
        path: "/pdf-a",
        nav_label: "PDF/A-2b",
        option_label: "PDF/A-2b — conversie și validare ISO 19005-2",
        title: "Convertește și validează PDF/A-2b local · PDF Editor Rust/WASM",
        description: "Convertește PDF-uri în format de arhivare ISO 19005-2 (PDF/A-2b) cu profil ICC sRGB, XMP sincronizat și fonturi încorporate, local în browser.",
        action_label: "Convertește în PDF/A-2b",
    },
    ToolSeo {
        operation: Operation::Compare,
        path: "/compare",
        nav_label: "Compară",
        option_label: "Compară PDF — diferențe vizuale",
        title: "Compară două PDF-uri vizual local · PDF Editor Rust/WASM",
        description: "Compară două PDF-uri pagină cu pagină în browser, cu raport de pixeli modificați și imagini PNG colorate pentru diferențe, fără upload.",
        action_label: "Compară documentele",
    },
    ToolSeo {
        operation: Operation::Nup,
        path: "/n-up",
        nav_label: "N-Up",
        option_label: "N-Up — mai multe pagini pe foaie",
        title: "Așază mai multe pagini PDF pe o foaie local · PDF Editor Rust/WASM",
        description: "Așază pagini PDF într-o grilă vectorială pentru tipărire pe foi A4 sau Letter, cu margini și spațiere configurabile, local în browser.",
        action_label: "Creează PDF N-Up",
    },
    ToolSeo {
        operation: Operation::SetBookmarks,
        path: "/bookmarks",
        nav_label: "Semne de carte",
        option_label: "Semne de carte — cuprins PDF",
        title: "Creează semne de carte și cuprins PDF local · PDF Editor Rust/WASM",
        description: "Creează, înlocuiește sau elimină semne de carte PDF ierarhice, cu titluri Unicode și destinații de pagină, direct în browser prin WASM.",
        action_label: "Salvează semnele de carte",
    },
    ToolSeo {
        operation: Operation::Ocr,
        path: "/ocr",
        nav_label: "OCR",
        option_label: "OCR PDF — recunoaște text din scanări",
        title: "OCR PDF în română și engleză local · PDF Editor WASM",
        description: "Recunoaște textul din PDF-uri scanate în română și engleză, exportă TXT și creează PDF cu text selectabil. Procesare OCR WASM fără upload.",
        action_label: "Recunoaște textul",
    },
    ToolSeo {
        operation: Operation::Flatten,
        path: "/flatten",
        nav_label: "Flatten",
        option_label: "Flatten — fixează formulare",
        title: "Fixează formulare PDF (Flatten AcroForm) · PDF Editor Rust/WASM",
        description: "Transformă câmpurile de formular AcroForm în conținut permanent păstrând linkurile și adnotările, local în browser.",
        action_label: "Fixează formularele",
    },
];

pub const HOME_TITLE: &str =
    "PDF Editor Rust/WASM · Editor PDF rapid, privat, 100% local în browser";
pub const HOME_DESCRIPTION: &str = "Editor PDF performant în Rust și WebAssembly: 27 de instrumente locale — Merge, Split, Compress, Adnotări, Formulare, Imagini ↔ PDF, Watermark, Redact, AES-256, PKCS#7, PDF/A-2b, Comparare vizuală, N-Up, Semne de carte, OCR română/engleză și Flatten.";

pub fn seo_for(operation: Operation) -> ToolSeo {
    TOOLS
        .iter()
        .copied()
        .find(|tool| tool.operation == operation)
        .unwrap_or(TOOLS[0])
}

pub fn operation_from_path(pathname: &str) -> Operation {
    let normalized = pathname.trim_end_matches('/');
    TOOLS
        .iter()
        .find(|tool| tool.path == normalized)
        .map_or(Operation::Merge, |tool| tool.operation)
}

pub fn initial_operation_from_location() -> Operation {
    web_sys::window()
        .and_then(|window| window.location().pathname().ok())
        .map_or(Operation::Merge, |path| operation_from_path(&path))
}

pub fn is_account_action_path(pathname: &str) -> bool {
    matches!(
        pathname.trim_end_matches('/'),
        "/verify-email" | "/reset-password"
    )
}

pub fn sync_head_and_url(operation: Operation, push_history: bool) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let current_path = window.location().pathname().unwrap_or_default();
    let is_home = current_path.is_empty() || current_path == "/";
    let tool = seo_for(operation);

    let (title, description, canonical_path) =
        if !push_history && is_home && operation == Operation::Merge {
            (HOME_TITLE, HOME_DESCRIPTION, "/")
        } else {
            (tool.title, tool.description, tool.path)
        };

    if let Some(document) = window.document() {
        document.set_title(title);
        set_meta_content(&document, "meta[name=\"description\"]", description);
        set_meta_content(&document, "meta[property=\"og:title\"]", title);
        set_meta_content(&document, "meta[property=\"og:description\"]", description);
        set_meta_content(&document, "meta[name=\"twitter:title\"]", title);
        set_meta_content(&document, "meta[name=\"twitter:description\"]", description);

        if let Ok(origin) = window.location().origin()
            && !origin.is_empty()
            && origin != "null"
        {
            let canonical_url = format!("{origin}{canonical_path}");
            let og_image_url = format!("{origin}/og-image.png");
            set_canonical(&document, &canonical_url);
            set_meta_content(&document, "meta[property=\"og:url\"]", &canonical_url);
            set_meta_content(&document, "meta[property=\"og:image\"]", &og_image_url);
            set_meta_content(&document, "meta[name=\"twitter:image\"]", &og_image_url);
        }
    }

    if push_history
        && !is_account_action_path(&current_path)
        && current_path.trim_end_matches('/') != tool.path
        && let Ok(history) = window.history()
    {
        let _ = history.push_state_with_url(&JsValue::NULL, "", Some(tool.path));
    }
}

fn set_meta_content(document: &web_sys::Document, selector: &str, content: &str) {
    if let Ok(Some(element)) = document.query_selector(selector) {
        let _ = element.set_attribute("content", content);
    }
}

fn set_canonical(document: &web_sys::Document, href: &str) {
    if let Ok(Some(element)) = document.query_selector("link[rel=\"canonical\"]") {
        let _ = element.set_attribute("href", href);
    } else if let Some(head) = document.head()
        && let Ok(link) = document.create_element("link")
    {
        let _ = link.set_attribute("rel", "canonical");
        let _ = link.set_attribute("href", href);
        let _ = head.append_child(&link);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn resolves_all_tool_routes_roundtrip() {
        let mut unique_paths = BTreeSet::new();
        let mut unique_titles = BTreeSet::new();
        for tool in TOOLS {
            assert!(tool.path.starts_with('/'));
            assert_eq!(operation_from_path(tool.path), tool.operation);
            assert_eq!(
                operation_from_path(&format!("{}/", tool.path)),
                tool.operation
            );
            assert_eq!(seo_for(tool.operation).path, tool.path);
            assert!(unique_paths.insert(tool.path));
            assert!(unique_titles.insert(tool.title));
            assert!(tool.description.chars().count() >= 70);
            assert!(tool.description.chars().count() <= 170);
        }
        assert_eq!(unique_paths.len(), 27);
        assert_eq!(operation_from_path("/"), Operation::Merge);
        assert_eq!(operation_from_path("/unknown-route"), Operation::Merge);
    }

    #[test]
    fn recognizes_account_action_paths() {
        assert!(is_account_action_path("/verify-email"));
        assert!(is_account_action_path("/reset-password/"));
        assert!(!is_account_action_path("/images-to-pdf"));
    }
}
