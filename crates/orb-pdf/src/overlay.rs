use std::collections::{BTreeMap, HashMap};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use serde::{Deserialize, Serialize};

use crate::forms::{
    FormFieldUpdate, PdfExportMode, PdfPageMetrics, append_incremental_update, circle_path,
    encode_winansi_pdf_literal, extract_form_fields, extract_page_metrics, extract_rect,
    flatten_form_pdf, has_visible_acroform_fields, next_available_obj_num, resolve_dict_array,
    resolve_dict_dict, resolve_dict_name, resolve_page_resources, wrap_multiline_text,
};
use crate::{PdfError, encode_pdf_text_string, load_pdf_document, resolve_object, resolve_pdf_string};

fn default_overlay_font_size() -> f32 {
    12.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PdfOverlayKind {
    Text,
    Checkmark,
    Cross,
    Dot,
    Whiteout,
}

impl PdfOverlayKind {
    fn as_pdf_name(self) -> &'static [u8] {
        match self {
            PdfOverlayKind::Text => b"Text",
            PdfOverlayKind::Checkmark => b"Checkmark",
            PdfOverlayKind::Cross => b"Cross",
            PdfOverlayKind::Dot => b"Dot",
            PdfOverlayKind::Whiteout => b"Whiteout",
        }
    }

    fn from_pdf_name(name: &[u8]) -> Option<Self> {
        match name {
            b"Text" => Some(PdfOverlayKind::Text),
            b"Checkmark" => Some(PdfOverlayKind::Checkmark),
            b"Cross" => Some(PdfOverlayKind::Cross),
            b"Dot" => Some(PdfOverlayKind::Dot),
            b"Whiteout" => Some(PdfOverlayKind::Whiteout),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PdfOverlayFont {
    #[default]
    Helvetica,
    Times,
    Courier,
}

impl PdfOverlayFont {
    fn as_pdf_name(self) -> &'static [u8] {
        match self {
            PdfOverlayFont::Helvetica => b"Helvetica",
            PdfOverlayFont::Times => b"Times",
            PdfOverlayFont::Courier => b"Courier",
        }
    }

    fn from_pdf_name(name: &[u8]) -> Self {
        match name {
            b"Times" => PdfOverlayFont::Times,
            b"Courier" => PdfOverlayFont::Courier,
            _ => PdfOverlayFont::Helvetica,
        }
    }

    fn base_font_name(self, bold: bool) -> &'static [u8] {
        match (self, bold) {
            (PdfOverlayFont::Helvetica, false) => b"Helvetica",
            (PdfOverlayFont::Helvetica, true) => b"Helvetica-Bold",
            (PdfOverlayFont::Times, false) => b"Times-Roman",
            (PdfOverlayFont::Times, true) => b"Times-Bold",
            (PdfOverlayFont::Courier, false) => b"Courier",
            (PdfOverlayFont::Courier, true) => b"Courier-Bold",
        }
    }

    fn is_mono(self) -> bool {
        matches!(self, PdfOverlayFont::Courier)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PdfOverlayColor {
    #[default]
    Black,
    Blue,
    Red,
}

impl PdfOverlayColor {
    fn as_pdf_name(self) -> &'static [u8] {
        match self {
            PdfOverlayColor::Black => b"Black",
            PdfOverlayColor::Blue => b"Blue",
            PdfOverlayColor::Red => b"Red",
        }
    }

    fn from_pdf_name(name: &[u8]) -> Self {
        match name {
            b"Blue" => PdfOverlayColor::Blue,
            b"Red" => PdfOverlayColor::Red,
            _ => PdfOverlayColor::Black,
        }
    }

    fn rgb_ops(self) -> &'static str {
        match self {
            PdfOverlayColor::Black => "0.07 0.09 0.12",
            PdfOverlayColor::Blue => "0.08 0.28 0.62",
            PdfOverlayColor::Red => "0.72 0.14 0.14",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfOverlay {
    pub id: String,
    pub page_index: usize,
    pub kind: PdfOverlayKind,
    /// PDF user-space rectangle `[x1, y1, x2, y2]` (origin bottom-left).
    pub rect: [f32; 4],
    #[serde(default)]
    pub text: String,
    #[serde(default = "default_overlay_font_size")]
    pub font_size: f32,
    #[serde(default)]
    pub font: PdfOverlayFont,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub color: PdfOverlayColor,
}

/// Extracts previously saved `/OrbOverlay` annotations from the PDF so editable
/// freeform overlays can be reloaded and modified across save cycles.
pub fn extract_overlays(doc: &Document, _pages: &[PdfPageMetrics]) -> Vec<PdfOverlay> {
    let mut out = Vec::new();
    let page_map = doc.get_pages();

    for (page_idx, (_page_num, page_id)) in page_map.into_iter().enumerate() {
        let Ok(page_dict) = doc.get_dictionary(page_id) else {
            continue;
        };
        let Some(annots) = resolve_dict_array(doc, page_dict, b"Annots") else {
            continue;
        };
        for annot_obj in annots {
            let Some(Object::Dictionary(annot_dict)) = resolve_object(doc, annot_obj) else {
                continue;
            };
            let Some(meta) = resolve_dict_dict(doc, annot_dict, b"OrbOverlay") else {
                continue;
            };
            let Some(kind_bytes) = resolve_dict_name(doc, meta, b"Kind") else {
                continue;
            };
            let Some(kind) = PdfOverlayKind::from_pdf_name(kind_bytes) else {
                continue;
            };
            let Some(rect) = extract_rect(doc, annot_dict) else {
                continue;
            };
            let id = resolve_pdf_string(doc, meta, b"Id")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("ovl-{page_idx}-{}", out.len() + 1));
            let text = resolve_pdf_string(doc, meta, b"Text")
                .or_else(|| resolve_pdf_string(doc, annot_dict, b"Contents"))
                .unwrap_or_default();
            let font = resolve_dict_name(doc, meta, b"Font")
                .map(PdfOverlayFont::from_pdf_name)
                .unwrap_or_default();
            let color = resolve_dict_name(doc, meta, b"Color")
                .map(PdfOverlayColor::from_pdf_name)
                .unwrap_or_default();
            let bold = meta
                .get(b"Bold")
                .ok()
                .and_then(|o| resolve_object(doc, o))
                .and_then(|o| o.as_bool().ok())
                .unwrap_or(false);
            let font_size = meta
                .get(b"FontSize")
                .ok()
                .and_then(|o| resolve_object(doc, o))
                .and_then(|o| match o {
                    Object::Real(r) => Some(*r),
                    Object::Integer(i) => Some(*i as f32),
                    _ => None,
                })
                .unwrap_or(12.0)
                .clamp(6.0, 72.0);

            out.push(PdfOverlay {
                id,
                page_index: page_idx,
                kind,
                rect,
                text,
                font_size,
                font,
                bold,
                color,
            });
        }
    }

    out
}

/// Applies form field updates (AcroForm or Dynamic XFA) and freeform page overlays
/// in either editable incremental-update mode or finalized flattened mode.
pub fn export_pdf_edits(
    raw_pdf: &[u8],
    updates: &[FormFieldUpdate],
    overlays: &[PdfOverlay],
    mode: PdfExportMode,
) -> Result<Vec<u8>, PdfError> {
    match mode {
        PdfExportMode::Incremental => {
            let after_forms = if updates.is_empty() {
                raw_pdf.to_vec()
            } else {
                crate::forms::apply_form_updates(raw_pdf, updates)?
            };
            let doc = load_pdf_document(&after_forms)?;
            apply_overlays_incremental(&after_forms, &doc, overlays)
        }
        PdfExportMode::Flattened => {
            let initial_doc = load_pdf_document(raw_pdf)?;
            let initial_pages = extract_page_metrics(&initial_doc);
            let initial_fields = extract_form_fields(&initial_doc, &initial_pages);
            let has_acro = has_visible_acroform_fields(&initial_fields);

            if !has_acro && crate::xfa::has_xfa(&initial_doc) && overlays.is_empty() {
                return crate::xfa::flatten_xfa_to_pdf(&initial_doc, updates);
            }

            let base_bytes = if has_acro {
                flatten_form_pdf(raw_pdf, updates)?
            } else if !updates.is_empty() {
                crate::forms::apply_form_updates(raw_pdf, updates)?
            } else {
                raw_pdf.to_vec()
            };

            let mut doc = load_pdf_document(&base_bytes)?;
            let existing_overlays = extract_overlays(&doc, &extract_page_metrics(&doc));
            if overlays.is_empty() && existing_overlays.is_empty() && !has_acro {
                // Plain document with no edits/overlays: still save cleanly
                let mut out = Vec::new();
                doc.save_to(&mut out).map_err(|e| {
                    PdfError::FormUpdate(format!("failed to serialize PDF: {e}"))
                })?;
                return Ok(out);
            }

            flatten_overlays_in_doc(&mut doc, overlays);
            let mut out = Vec::new();
            doc.save_to(&mut out).map_err(|e| {
                PdfError::FormUpdate(format!("failed to serialize flattened overlay PDF: {e}"))
            })?;
            Ok(out)
        }
    }
}

fn is_orb_overlay_annot(doc: &Document, annot_obj: &Object) -> bool {
    match resolve_object(doc, annot_obj) {
        Some(Object::Dictionary(d)) => d.has(b"OrbOverlay"),
        _ => false,
    }
}

fn overlay_z_rank(kind: PdfOverlayKind) -> u8 {
    match kind {
        PdfOverlayKind::Whiteout => 0,
        _ => 1,
    }
}

fn sorted_overlays_by_page(overlays: &[PdfOverlay]) -> BTreeMap<usize, Vec<&PdfOverlay>> {
    let mut map: BTreeMap<usize, Vec<&PdfOverlay>> = BTreeMap::new();
    for ov in overlays {
        if ov.kind == PdfOverlayKind::Text && ov.text.trim().is_empty() {
            continue;
        }
        map.entry(ov.page_index).or_default().push(ov);
    }
    for list in map.values_mut() {
        list.sort_by_key(|ov| overlay_z_rank(ov.kind));
    }
    map
}

fn make_overlay_font_dict(font: PdfOverlayFont, bold: bool) -> Object {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"Font".to_vec()));
    dict.set("Subtype", Object::Name(b"Type1".to_vec()));
    dict.set("BaseFont", Object::Name(font.base_font_name(bold).to_vec()));
    dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    Object::Dictionary(dict)
}

fn build_overlay_appearance_stream(
    overlay: &PdfOverlay,
    page_rotation: i32,
    font_ref: Option<ObjectId>,
) -> Object {
    let rx1 = overlay.rect[0].min(overlay.rect[2]);
    let ry1 = overlay.rect[1].min(overlay.rect[3]);
    let rx2 = overlay.rect[0].max(overlay.rect[2]);
    let ry2 = overlay.rect[1].max(overlay.rect[3]);
    let w = (rx2 - rx1).max(4.0);
    let h = (ry2 - ry1).max(4.0);

    let rot = page_rotation.rem_euclid(360);
    let (u, v, rot_cm) = match rot {
        90 => (h, w, Some(format!("0 1 -1 0 {w:.2} 0 cm\n"))),
        180 => (w, h, Some(format!("-1 0 0 -1 {w:.2} {h:.2} cm\n"))),
        270 => (h, w, Some(format!("0 -1 1 0 0 {h:.2} cm\n"))),
        _ => (w, h, None),
    };

    let mut ops = String::new();
    ops.push_str("q\n");
    if let Some(cm) = rot_cm {
        ops.push_str(&cm);
    }

    let rgb = overlay.color.rgb_ops();
    match overlay.kind {
        PdfOverlayKind::Whiteout => {
            ops.push_str(&format!("1 1 1 rg 0 0 {u:.2} {v:.2} re f\n"));
        }
        PdfOverlayKind::Checkmark => {
            let stroke_w = (u.min(v) * 0.14).clamp(1.2, 4.5);
            ops.push_str(&format!(
                "{rgb} RG {stroke_w:.2} w 1 J 1 j \
                 {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l S\n",
                u * 0.15,
                v * 0.48,
                u * 0.39,
                v * 0.20,
                u * 0.85,
                v * 0.80
            ));
        }
        PdfOverlayKind::Cross => {
            let stroke_w = (u.min(v) * 0.14).clamp(1.2, 4.5);
            ops.push_str(&format!(
                "{rgb} RG {stroke_w:.2} w 1 J \
                 {:.2} {:.2} m {:.2} {:.2} l \
                 {:.2} {:.2} m {:.2} {:.2} l S\n",
                u * 0.20,
                v * 0.20,
                u * 0.80,
                v * 0.80,
                u * 0.20,
                v * 0.80,
                u * 0.80,
                v * 0.20
            ));
        }
        PdfOverlayKind::Dot => {
            let r = (u.min(v) * 0.36).max(1.5);
            let k = r * 0.5523;
            ops.push_str(&format!("{rgb} rg\n"));
            ops.push_str(&circle_path(u * 0.5, v * 0.5, r, k));
            ops.push_str("f\n");
        }
        PdfOverlayKind::Text => {
            let font_size = overlay.font_size.clamp(6.0, 72.0);
            let pad_x = 2.0_f32;
            let max_w = (u - pad_x * 2.0).max(font_size);
            let lines = wrap_multiline_text(&overlay.text, max_w, font_size, overlay.font.is_mono());
            let line_h = font_size * 1.24;
            let mut y = v - 2.0 - font_size * 0.88;

            ops.push_str(&format!("BT /F1 {font_size:.2} Tf {rgb} rg\n"));
            for line in &lines {
                if y < -font_size * 0.5 {
                    break;
                }
                if !line.is_empty() {
                    let esc = encode_winansi_pdf_literal(line);
                    ops.push_str(&format!("1 0 0 1 {pad_x:.2} {y:.2} Tm ({esc}) Tj\n"));
                }
                y -= line_h;
            }
            ops.push_str("ET\n");
        }
    }

    ops.push_str("Q\n");

    let bytes = ops.into_bytes();
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Form".to_vec()));
    dict.set("FormType", Object::Integer(1));
    dict.set(
        "BBox",
        Object::Array(vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(w),
            Object::Real(h),
        ]),
    );
    dict.set(
        "Matrix",
        Object::Array(vec![
            Object::Integer(1),
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(1),
            Object::Integer(0),
            Object::Integer(0),
        ]),
    );
    if let Some(fref) = font_ref {
        let mut fonts = Dictionary::new();
        fonts.set("F1", Object::Reference(fref));
        let mut res = Dictionary::new();
        res.set("Font", Object::Dictionary(fonts));
        dict.set("Resources", Object::Dictionary(res));
    }
    dict.set("Length", Object::Integer(bytes.len() as i64));
    Object::Stream(Stream::new(dict, bytes))
}

fn build_overlay_annotation_dict(
    overlay: &PdfOverlay,
    page_id: ObjectId,
    ap_stream_id: ObjectId,
) -> Dictionary {
    let rx1 = overlay.rect[0].min(overlay.rect[2]);
    let ry1 = overlay.rect[1].min(overlay.rect[3]);
    let rx2 = overlay.rect[0].max(overlay.rect[2]);
    let ry2 = overlay.rect[1].max(overlay.rect[3]);

    let subtype: &[u8] = match overlay.kind {
        PdfOverlayKind::Text => b"FreeText",
        PdfOverlayKind::Whiteout => b"Square",
        PdfOverlayKind::Checkmark | PdfOverlayKind::Cross | PdfOverlayKind::Dot => b"Stamp",
    };

    let mut meta = Dictionary::new();
    meta.set("Id", Object::String(overlay.id.as_bytes().to_vec(), StringFormat::Literal));
    meta.set("Kind", Object::Name(overlay.kind.as_pdf_name().to_vec()));
    meta.set("Font", Object::Name(overlay.font.as_pdf_name().to_vec()));
    meta.set("FontSize", Object::Real(overlay.font_size.clamp(6.0, 72.0)));
    meta.set("Bold", Object::Boolean(overlay.bold));
    meta.set("Color", Object::Name(overlay.color.as_pdf_name().to_vec()));
    if overlay.kind == PdfOverlayKind::Text {
        meta.set("Text", encode_pdf_text_string(&overlay.text));
    }

    let mut ap = Dictionary::new();
    ap.set("N", Object::Reference(ap_stream_id));

    let mut annot = Dictionary::new();
    annot.set("Type", Object::Name(b"Annot".to_vec()));
    annot.set("Subtype", Object::Name(subtype.to_vec()));
    annot.set(
        "Rect",
        Object::Array(vec![
            Object::Real(rx1),
            Object::Real(ry1),
            Object::Real(rx2),
            Object::Real(ry2),
        ]),
    );
    annot.set("P", Object::Reference(page_id));
    annot.set("F", Object::Integer(4)); // Print flag
    annot.set(
        "Border",
        Object::Array(vec![Object::Integer(0), Object::Integer(0), Object::Integer(0)]),
    );
    annot.set("AP", Object::Dictionary(ap));
    annot.set("OrbOverlay", Object::Dictionary(meta));

    if overlay.kind == PdfOverlayKind::Text {
        annot.set("Contents", encode_pdf_text_string(&overlay.text));
        let da = format!(
            "/Helv {:.1} Tf {} rg",
            overlay.font_size.clamp(6.0, 72.0),
            overlay.color.rgb_ops()
        );
        annot.set("DA", Object::String(da.into_bytes(), StringFormat::Literal));
    }

    annot
}

/// Appends freeform overlays as standard PDF annotations with crisp `/AP /N`
/// appearance streams and `/OrbOverlay` round-trip metadata in a spec-compliant
/// incremental update.
pub(crate) fn apply_overlays_incremental(
    raw_pdf: &[u8],
    doc: &Document,
    overlays: &[PdfOverlay],
) -> Result<Vec<u8>, PdfError> {
    let pages_metrics = extract_page_metrics(doc);
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let by_page = sorted_overlays_by_page(overlays);

    let mut next_obj_num = next_available_obj_num(doc);
    let mut new_objects: BTreeMap<u32, (u16, Object)> = BTreeMap::new();
    let mut font_cache: HashMap<(PdfOverlayFont, bool), ObjectId> = HashMap::new();
    let mut any_page_changed = false;

    for (page_idx, &page_id) in page_ids.iter().enumerate() {
        let Ok(page_dict) = doc.get_dictionary(page_id) else {
            continue;
        };
        let existing_annots = resolve_dict_array(doc, page_dict, b"Annots")
            .map(|a| a.to_vec())
            .unwrap_or_default();

        let had_orb_overlays = existing_annots
            .iter()
            .any(|a| is_orb_overlay_annot(doc, a));
        let new_page_overlays = by_page.get(&page_idx);

        if !had_orb_overlays && new_page_overlays.is_none() {
            continue;
        }

        any_page_changed = true;
        let rotation = pages_metrics
            .get(page_idx)
            .map(|m| m.rotation)
            .unwrap_or(0);

        let mut kept_annots: Vec<Object> = existing_annots
            .into_iter()
            .filter(|a| !is_orb_overlay_annot(doc, a))
            .collect();

        if let Some(list) = new_page_overlays {
            for ov in list {
                let font_ref = if ov.kind == PdfOverlayKind::Text {
                    let key = (ov.font, ov.bold);
                    let fid = *font_cache.entry(key).or_insert_with(|| {
                        let id = (next_obj_num, 0);
                        next_obj_num += 1;
                        new_objects.insert(id.0, (0, make_overlay_font_dict(ov.font, ov.bold)));
                        id
                    });
                    Some(fid)
                } else {
                    None
                };

                let ap_id = (next_obj_num, 0);
                next_obj_num += 1;
                let ap_obj = build_overlay_appearance_stream(ov, rotation, font_ref);
                new_objects.insert(ap_id.0, (0, ap_obj));

                let annot_id = (next_obj_num, 0);
                next_obj_num += 1;
                let annot_dict = build_overlay_annotation_dict(ov, page_id, ap_id);
                new_objects.insert(annot_id.0, (0, Object::Dictionary(annot_dict)));
                kept_annots.push(Object::Reference(annot_id));
            }
        }

        let mut updated_page = page_dict.clone();
        if kept_annots.is_empty() {
            updated_page.remove(b"Annots");
        } else {
            updated_page.set("Annots", Object::Array(kept_annots));
        }
        new_objects.insert(page_id.0, (page_id.1, Object::Dictionary(updated_page)));
    }

    if !any_page_changed {
        return Ok(raw_pdf.to_vec());
    }

    append_incremental_update(raw_pdf, doc, new_objects, next_obj_num)
}

/// Removes `/OrbOverlay` annotations and bakes all supplied overlays permanently
/// into each page's `/Resources /XObject` and `/Contents` stream.
pub(crate) fn flatten_overlays_in_doc(doc: &mut Document, overlays: &[PdfOverlay]) {
    let pages_metrics = extract_page_metrics(doc);
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let by_page = sorted_overlays_by_page(overlays);
    let mut font_cache: HashMap<(PdfOverlayFont, bool), ObjectId> = HashMap::new();

    for (page_idx, &page_id) in page_ids.iter().enumerate() {
        // Strip any existing /OrbOverlay annotations from this page while keeping other annots (/Link etc.)
        let cleaned_annots: Option<Vec<Object>> = {
            let Ok(page_dict) = doc.get_dictionary(page_id) else {
                continue;
            };
            resolve_dict_array(doc, page_dict, b"Annots").and_then(|arr| {
                if arr.iter().any(|a| is_orb_overlay_annot(doc, a)) {
                    Some(
                        arr.iter()
                            .filter(|a| !is_orb_overlay_annot(doc, a))
                            .cloned()
                            .collect(),
                    )
                } else {
                    None
                }
            })
        };

        if let Some(kept) = cleaned_annots {
            if let Ok(page_dict) = doc.get_dictionary_mut(page_id) {
                if kept.is_empty() {
                    page_dict.remove(b"Annots");
                } else {
                    page_dict.set("Annots", Object::Array(kept));
                }
            }
        }

        let Some(page_overlays) = by_page.get(&page_idx) else {
            continue;
        };

        let rotation = pages_metrics
            .get(page_idx)
            .map(|m| m.rotation)
            .unwrap_or(0);

        let mut resources = resolve_page_resources(doc, page_id);
        let mut xobjects = resolve_dict_dict(doc, &resources, b"XObject")
            .cloned()
            .unwrap_or_default();

        let mut ops = String::from("Q\n");
        for (idx, ov) in page_overlays.iter().enumerate() {
            let font_ref = if ov.kind == PdfOverlayKind::Text {
                let key = (ov.font, ov.bold);
                let fid = *font_cache
                    .entry(key)
                    .or_insert_with(|| doc.add_object(make_overlay_font_dict(ov.font, ov.bold)));
                Some(fid)
            } else {
                None
            };

            let xobj_stream = build_overlay_appearance_stream(ov, rotation, font_ref);
            let xobj_id = doc.add_object(xobj_stream);

            let mut xobj_name = format!("OrbOvl{idx}");
            let mut suffix = 0usize;
            while xobjects.has(xobj_name.as_bytes()) {
                suffix += 1;
                xobj_name = format!("OrbOvl{idx}_{suffix}");
            }
            xobjects.set(xobj_name.as_bytes(), Object::Reference(xobj_id));

            let rx1 = ov.rect[0].min(ov.rect[2]);
            let ry1 = ov.rect[1].min(ov.rect[3]);
            ops.push_str(&format!(
                "q\n1 0 0 1 {rx1:.4} {ry1:.4} cm\n/{xobj_name} Do\nQ\n"
            ));
        }

        resources.set("XObject", Object::Dictionary(xobjects));

        let q_stream_id = doc.add_object(Object::Stream(Stream::new(
            Dictionary::from_iter(vec![("Length", Object::Integer(2))]),
            b"q\n".to_vec(),
        )));
        let ops_bytes = ops.into_bytes();
        let draw_stream_id = doc.add_object(Object::Stream(Stream::new(
            Dictionary::from_iter(vec![("Length", Object::Integer(ops_bytes.len() as i64))]),
            ops_bytes,
        )));

        let existing_contents: Vec<Object> = {
            let Ok(page_dict) = doc.get_dictionary(page_id) else {
                continue;
            };
            match page_dict.get(b"Contents").ok() {
                Some(Object::Reference(cid)) => match doc.get_object(*cid).ok() {
                    Some(Object::Array(arr)) => arr.clone(),
                    _ => vec![Object::Reference(*cid)],
                },
                Some(Object::Array(arr)) => arr.clone(),
                _ => Vec::new(),
            }
        };

        let mut new_contents = Vec::with_capacity(existing_contents.len() + 2);
        new_contents.push(Object::Reference(q_stream_id));
        new_contents.extend(existing_contents);
        new_contents.push(Object::Reference(draw_stream_id));

        if let Ok(page_dict) = doc.get_dictionary_mut(page_id) {
            page_dict.set("Resources", Object::Dictionary(resources));
            page_dict.set("Contents", Object::Array(new_contents));
        }
    }
}
