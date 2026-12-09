pub mod fixture;
pub mod forms;
pub mod overlay;
pub mod signature;
pub mod trust;
pub mod xfa;

use lopdf::{Document, Object};
use orb_ir::{Diagnostic, DiagnosticSeverity};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use forms::{
    FormChoiceOption, FormFieldType, FormFieldUpdate, FormFieldValue, PdfExportMode, PdfFormField,
    PdfPageMetrics, TextFieldAlign, apply_form_updates, export_pdf_with_mode, flatten_form_pdf,
};
pub use overlay::{
    PdfOverlay, PdfOverlayColor, PdfOverlayFont, PdfOverlayKind, export_pdf_edits,
};
pub use signature::{
    CertificateInfo, CoverageStatus, IntegrityStatus, PdfSignatureReport,
};
pub use trust::{CertificateTrustProvider, TrustEvaluation, TrustStatus, WebTrustProvider};
pub use xfa::{XfaField, XfaFormDocument, XfaFormKind, XfaItem, XfaSection};

#[derive(Debug, Error)]
pub enum PdfError {
    #[error("failed to parse PDF structure: {0}")]
    Parse(String),
    #[error("PDF is password-protected; encrypted PDFs that require an open password are not yet supported")]
    Encrypted,
    #[error("no AcroForm dictionary found in PDF")]
    NoAcroForm,
    #[error("failed to locate PDF cross-reference table for incremental update")]
    MissingXref,
    #[error("PDF form update error: {0}")]
    FormUpdate(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfOutlineItem {
    pub id: String,
    pub title: String,
    pub page_index: Option<usize>,
    pub level: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfInspection {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub pdf_version: String,
    pub page_count: usize,
    pub pages: Vec<PdfPageMetrics>,
    pub outline: Vec<PdfOutlineItem>,
    pub form_fields: Vec<PdfFormField>,
    pub xfa_form: Option<XfaFormDocument>,
    pub overlays: Vec<PdfOverlay>,
    pub signatures: Vec<PdfSignatureReport>,
    pub has_signatures: bool,
    pub has_forms: bool,
    pub diagnostics: Vec<Diagnostic>,
}

/// Loads a PDF document from memory, automatically unlocking owner-password-restricted PDFs
/// that use an empty user password (standard for many fillable government/HR/Adobe forms).
pub(crate) fn load_pdf_document(raw_bytes: &[u8]) -> Result<Document, PdfError> {
    let options = lopdf::LoadOptions::with_password("");
    let doc = match Document::load_mem_with_options(raw_bytes, options) {
        Ok(d) => d,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => {
            return Err(PdfError::Encrypted);
        }
        Err(e) => return Err(PdfError::Parse(e.to_string())),
    };

    if doc.is_encrypted() {
        return Err(PdfError::Encrypted);
    }

    Ok(doc)
}

pub fn inspect_pdf(
    raw_bytes: &[u8],
    filename: Option<&str>,
    trust_provider: &dyn CertificateTrustProvider,
) -> Result<PdfInspection, PdfError> {
    let doc = load_pdf_document(raw_bytes)?;

    let mut diagnostics = Vec::new();
    if doc.was_encrypted() {
        diagnostics.push(Diagnostic {
            severity: DiagnosticSeverity::Info,
            code: "PDF_OWNER_ENCRYPTED".into(),
            message: "This PDF has owner-password security restrictions with no open password. Orb unlocked it locally so you can inspect and fill form fields; incremental exports preserve original encryption.".into(),
        });
    }

    let (title, author, subject) = extract_info_metadata(&doc);
    let fallback_title = filename.map(|f| {
        f.rsplit_once('.')
            .map(|(stem, _)| stem.to_string())
            .unwrap_or_else(|| f.to_string())
    });

    let pages = forms::extract_page_metrics(&doc);
    let outline = extract_outline(&doc);
    let form_fields = forms::extract_form_fields(&doc, &pages);
    let overlays = overlay::extract_overlays(&doc, &pages);
    let signatures = signature::inspect_signatures(raw_bytes, &doc, &pages, trust_provider);

    let has_signatures = !signatures.is_empty();
    let has_acroform = forms::has_visible_acroform_fields(&form_fields);
    let xfa_form = xfa::extract_xfa_form(&doc, has_acroform);
    let has_xfa_fields = xfa_form
        .as_ref()
        .map(|x| {
            x.fields
                .iter()
                .any(|f| f.field_type != FormFieldType::Signature)
        })
        .unwrap_or(false);
    let has_forms = has_acroform || has_xfa_fields;

    if xfa::has_xfa(&doc) {
        if has_acroform {
            diagnostics.push(Diagnostic {
                severity: DiagnosticSeverity::Warning,
                code: "PDF_XFA_HYBRID".into(),
                message: "This PDF includes both AcroForm and legacy XFA definitions. Exporting updates the AcroForm fields and clears stale XFA overrides so filled values display reliably across PDF viewers.".into(),
            });
        } else if has_xfa_fields {
            diagnostics.push(Diagnostic {
                severity: DiagnosticSeverity::Info,
                code: "PDF_XFA_DYNAMIC".into(),
                message: "This PDF uses a Dynamic XFA form. Orb parsed its XFA template and datasets for interactive editing. Export Editable PDF updates the embedded XFA datasets incrementally, while Export Flattened PDF renders a standalone standard PDF readable in any viewer.".into(),
            });
        } else {
            diagnostics.push(Diagnostic {
                severity: DiagnosticSeverity::Warning,
                code: "PDF_XFA_ONLY".into(),
                message: "This PDF contains an XFA package without parseable interactive fields.".into(),
            });
        }
    }

    if has_signatures && has_forms {
        let fillable_acro = form_fields
            .iter()
            .any(|f| f.field_type != FormFieldType::Signature && !f.read_only && !f.hidden);
        let fillable_xfa = !has_acroform
            && xfa_form
                .as_ref()
                .map(|x| {
                    x.fields
                        .iter()
                        .any(|f| f.field_type != FormFieldType::Signature && !f.read_only)
                })
                .unwrap_or(false);
        if fillable_acro || fillable_xfa {
            diagnostics.push(Diagnostic {
                severity: DiagnosticSeverity::Warning,
                code: "PDF_SIGNED_WITH_FORMS".into(),
                message: "This PDF contains digital signatures. Exporting filled form fields appends an incremental update, which preserves prior revisions but may mark signatures as having post-signing modifications.".into(),
            });
        }
    }

    let xfa_title = xfa_form.as_ref().and_then(|x| x.title.clone());

    Ok(PdfInspection {
        title: title.or(xfa_title).or(fallback_title),
        author,
        subject,
        pdf_version: doc.version.clone(),
        page_count: pages.len(),
        pages,
        outline,
        form_fields,
        xfa_form,
        overlays,
        signatures,
        has_signatures,
        has_forms,
        diagnostics,
    })
}

fn extract_info_metadata(doc: &Document) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(info_ref) = doc.trailer.get(b"Info") else {
        return (None, None, None);
    };
    let info_dict = match info_ref {
        Object::Reference(id) => doc.get_dictionary(*id).ok(),
        Object::Dictionary(d) => Some(d),
        _ => None,
    };
    let Some(dict) = info_dict else {
        return (None, None, None);
    };
    (
        resolve_pdf_string(doc, dict, b"Title"),
        resolve_pdf_string(doc, dict, b"Author"),
        resolve_pdf_string(doc, dict, b"Subject"),
    )
}

pub(crate) fn resolve_object<'a>(doc: &'a Document, mut obj: &'a Object) -> Option<&'a Object> {
    for _ in 0..8 {
        match obj {
            Object::Reference(id) => {
                obj = doc.get_object(*id).ok()?;
            }
            other => return Some(other),
        }
    }
    None
}

pub(crate) fn resolve_pdf_string(
    doc: &Document,
    dict: &lopdf::Dictionary,
    key: &[u8],
) -> Option<String> {
    let raw = dict.get(key).ok()?;
    let obj = resolve_object(doc, raw)?;
    pdf_object_to_string(obj)
}

pub(crate) fn read_pdf_string(dict: &lopdf::Dictionary, key: &[u8]) -> Option<String> {
    let obj = dict.get(key).ok()?;
    pdf_object_to_string(obj)
}

pub(crate) fn pdf_object_to_string(obj: &Object) -> Option<String> {
    match obj {
        Object::String(bytes, _) => Some(decode_pdf_text_string(bytes)),
        Object::Name(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    }
}

/// Encodes a Rust string into a spec-compliant PDF text string (`ISO 32000-1 §7.9.2.2`):
/// pure ASCII uses literal strings, while any non-ASCII Unicode uses UTF-16BE with BOM (`0xFE 0xFF`).
pub(crate) fn encode_pdf_text_string(s: &str) -> Object {
    if s.is_ascii() {
        Object::String(s.as_bytes().to_vec(), lopdf::StringFormat::Literal)
    } else {
        let mut bytes = Vec::with_capacity(2 + s.len() * 2);
        bytes.push(0xFE);
        bytes.push(0xFF);
        for unit in s.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        Object::String(bytes, lopdf::StringFormat::Hexadecimal)
    }
}

pub(crate) fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else if bytes.is_ascii() {
        String::from_utf8_lossy(bytes).into_owned()
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_string()
    } else {
        bytes.iter().map(|&b| decode_pdf_doc_encoding_byte(b)).collect()
    }
}

/// ISO 32000-1 Annex D.2 PDFDocEncoding mapping for bytes 0x00..=0xFF.
fn decode_pdf_doc_encoding_byte(b: u8) -> char {
    match b {
        0x18 => '\u{02D8}', // breve
        0x19 => '\u{02C7}', // caron
        0x1A => '\u{02C6}', // circumflex
        0x1B => '\u{02D9}', // dotaccent
        0x1C => '\u{02DD}', // hungarumlaut
        0x1D => '\u{02DB}', // ogonek
        0x1E => '\u{02DA}', // ring
        0x1F => '\u{02DC}', // tilde
        0x80 => '\u{2022}', // bullet
        0x81 => '\u{2020}', // dagger
        0x82 => '\u{2021}', // daggerdbl
        0x83 => '\u{2026}', // ellipsis
        0x84 => '\u{2014}', // emdash
        0x85 => '\u{2013}', // endash
        0x86 => '\u{0192}', // florin
        0x87 => '\u{2044}', // fraction
        0x88 => '\u{2039}', // guilsinglleft
        0x89 => '\u{203A}', // guilsinglright
        0x8A => '\u{2212}', // minus
        0x8B => '\u{2030}', // perthousand
        0x8C => '\u{201E}', // quotedblbase
        0x8D => '\u{201C}', // quotedblleft
        0x8E => '\u{201D}', // quotedblright
        0x8F => '\u{2018}', // quoteleft
        0x90 => '\u{2019}', // quoteright
        0x91 => '\u{201A}', // quotesinglbase
        0x92 => '\u{2122}', // trademark
        0x93 => '\u{FB01}', // fi
        0x94 => '\u{FB02}', // fl
        0x95 => '\u{0141}', // Lslash
        0x96 => '\u{0152}', // OE
        0x97 => '\u{0160}', // Scaron
        0x98 => '\u{0178}', // Ydieresis
        0x99 => '\u{017D}', // Zcaron
        0x9A => '\u{0131}', // dotlessi
        0x9B => '\u{0142}', // lslash
        0x9C => '\u{0153}', // oe
        0x9D => '\u{0161}', // scaron
        0x9E => '\u{017E}', // zcaron
        0xA0 => '\u{20AC}', // Euro
        _ => char::from(b),
    }
}

fn extract_outline(doc: &Document) -> Vec<PdfOutlineItem> {
    let mut items = Vec::new();
    let page_id_to_index: std::collections::HashMap<lopdf::ObjectId, usize> = doc
        .get_pages()
        .into_iter()
        .enumerate()
        .map(|(idx, (_num, id))| (id, idx))
        .collect();

    let Ok(catalog) = doc.catalog() else {
        return items;
    };
    let Ok(outlines_obj) = catalog.get(b"Outlines") else {
        return items;
    };
    let outlines_dict = match outlines_obj {
        Object::Reference(id) => doc.get_dictionary(*id).ok(),
        Object::Dictionary(d) => Some(d),
        _ => None,
    };
    let Some(root) = outlines_dict else {
        return items;
    };
    if let Ok(Object::Reference(first_id)) = root.get(b"First") {
        let mut next_num = 1usize;
        walk_outline_siblings(
            doc,
            *first_id,
            1,
            &page_id_to_index,
            &mut items,
            &mut next_num,
            0,
        );
    }
    items
}

fn walk_outline_siblings(
    doc: &Document,
    mut current_id: lopdf::ObjectId,
    level: u8,
    page_map: &std::collections::HashMap<lopdf::ObjectId, usize>,
    out: &mut Vec<PdfOutlineItem>,
    next_num: &mut usize,
    depth: usize,
) {
    if depth > 12 {
        return;
    }
    let mut visited = std::collections::HashSet::new();
    while visited.insert(current_id) {
        let Ok(dict) = doc.get_dictionary(current_id) else {
            break;
        };
        if let Some(title) = read_pdf_string(dict, b"Title") {
            let page_index = resolve_outline_page(doc, dict, page_map);
            let id = format!("pdf-outline-{}", *next_num);
            *next_num += 1;
            out.push(PdfOutlineItem {
                id,
                title,
                page_index,
                level: level.clamp(1, 6),
            });
        }
        if let Ok(Object::Reference(child_id)) = dict.get(b"First") {
            walk_outline_siblings(
                doc,
                *child_id,
                level + 1,
                page_map,
                out,
                next_num,
                depth + 1,
            );
        }
        match dict.get(b"Next") {
            Ok(Object::Reference(next_id)) => current_id = *next_id,
            _ => break,
        }
    }
}

fn resolve_outline_page(
    doc: &Document,
    dict: &lopdf::Dictionary,
    page_map: &std::collections::HashMap<lopdf::ObjectId, usize>,
) -> Option<usize> {
    if let Ok(dest) = dict.get(b"Dest") {
        if let Some(idx) = dest_object_to_page(doc, dest, page_map) {
            return Some(idx);
        }
    }
    if let Ok(action) = dict.get(b"A") {
        let act_dict = match action {
            Object::Reference(id) => doc.get_dictionary(*id).ok(),
            Object::Dictionary(d) => Some(d),
            _ => None,
        };
        if let Some(ad) = act_dict {
            if let Ok(d) = ad.get(b"D") {
                return dest_object_to_page(doc, d, page_map);
            }
        }
    }
    None
}

fn dest_object_to_page(
    doc: &Document,
    dest: &Object,
    page_map: &std::collections::HashMap<lopdf::ObjectId, usize>,
) -> Option<usize> {
    let arr = match dest {
        Object::Array(a) => a,
        Object::Reference(id) => match doc.get_object(*id).ok()? {
            Object::Array(a) => a,
            _ => return None,
        },
        _ => return None,
    };
    match arr.first()? {
        Object::Reference(page_id) => page_map.get(page_id).copied(),
        Object::Integer(page_num) if *page_num >= 0 => Some(*page_num as usize),
        _ => None,
    }
}
