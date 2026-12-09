use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};

use crate::{
    PdfError, encode_pdf_text_string, load_pdf_document, pdf_object_to_string, resolve_object,
    resolve_pdf_string,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageMetrics {
    pub page_index: usize,
    pub width: f32,
    pub height: f32,
    pub media_box: [f32; 4],
    pub crop_box: [f32; 4],
    pub rotation: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FormFieldType {
    Text,
    Checkbox,
    Radio,
    Dropdown,
    Listbox,
    Signature,
    Button,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextFieldAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormChoiceOption {
    pub export_value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum FormFieldValue {
    Text(String),
    Bool(bool),
    Choice(String),
    MultiChoice(Vec<String>),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PdfExportMode {
    #[default]
    Incremental,
    Flattened,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfFormField {
    pub id: String,
    pub object_id: (u32, u16),
    pub parent_object_id: Option<(u32, u16)>,
    pub name: String,
    pub tooltip: Option<String>,
    pub field_type: FormFieldType,
    pub page_index: usize,
    /// PDF user-space [x1, y1, x2, y2] with origin at bottom-left
    pub rect: [f32; 4],
    pub value: FormFieldValue,
    pub default_value: FormFieldValue,
    pub options: Vec<String>,
    pub choice_options: Vec<FormChoiceOption>,
    pub on_state: Option<String>,
    pub option_label: Option<String>,
    pub multiline: bool,
    pub password: bool,
    pub comb: bool,
    pub editable: bool,
    pub multi_select: bool,
    pub mutually_exclusive: bool,
    pub no_toggle_to_off: bool,
    pub read_only: bool,
    pub required: bool,
    pub hidden: bool,
    pub max_len: Option<usize>,
    pub alignment: TextFieldAlign,
    pub font_size: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormFieldUpdate {
    pub field_name: String,
    pub value: FormFieldValue,
}

pub fn extract_page_metrics(doc: &Document) -> Vec<PdfPageMetrics> {
    let mut result = Vec::new();
    for (idx, (_, page_id)) in doc.get_pages().into_iter().enumerate() {
        let media_box = resolve_inherited_box(doc, page_id, b"MediaBox")
            .unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let crop_box = resolve_inherited_box(doc, page_id, b"CropBox").unwrap_or(media_box);
        let rotation = resolve_inherited_int(doc, page_id, b"Rotate").unwrap_or(0) as i32;

        let raw_w = (crop_box[2] - crop_box[0]).abs();
        let raw_h = (crop_box[3] - crop_box[1]).abs();
        let (width, height) = if rotation.rem_euclid(180) == 90 {
            (raw_h, raw_w)
        } else {
            (raw_w, raw_h)
        };

        result.push(PdfPageMetrics {
            page_index: idx,
            width,
            height,
            media_box,
            crop_box,
            rotation,
        });
    }
    result
}

fn resolve_inherited_box(doc: &Document, mut oid: ObjectId, key: &[u8]) -> Option<[f32; 4]> {
    for _ in 0..16 {
        let dict = doc.get_dictionary(oid).ok()?;
        if let Some(arr) = resolve_dict_array(doc, dict, key) {
            if arr.len() >= 4 {
                return Some([
                    obj_to_f32(resolve_object(doc, &arr[0])?)?,
                    obj_to_f32(resolve_object(doc, &arr[1])?)?,
                    obj_to_f32(resolve_object(doc, &arr[2])?)?,
                    obj_to_f32(resolve_object(doc, &arr[3])?)?,
                ]);
            }
        }
        match dict.get(b"Parent").ok() {
            Some(Object::Reference(parent)) => oid = *parent,
            _ => break,
        }
    }
    None
}

fn resolve_inherited_int(doc: &Document, mut oid: ObjectId, key: &[u8]) -> Option<i64> {
    for _ in 0..16 {
        let dict = doc.get_dictionary(oid).ok()?;
        if let Some(n) = resolve_dict_int(doc, dict, key) {
            return Some(n);
        }
        match dict.get(b"Parent").ok() {
            Some(Object::Reference(parent)) => oid = *parent,
            _ => break,
        }
    }
    None
}

pub(crate) fn resolve_dict_entry<'a>(
    doc: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Object> {
    let raw = dict.get(key).ok()?;
    resolve_object(doc, raw)
}

pub(crate) fn resolve_dict_dict<'a>(
    doc: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Dictionary> {
    match resolve_dict_entry(doc, dict, key)? {
        Object::Dictionary(d) => Some(d),
        _ => None,
    }
}

pub(crate) fn resolve_dict_array<'a>(
    doc: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a [Object]> {
    match resolve_dict_entry(doc, dict, key)? {
        Object::Array(a) => Some(a.as_slice()),
        _ => None,
    }
}

pub(crate) fn resolve_dict_name<'a>(
    doc: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a [u8]> {
    match resolve_dict_entry(doc, dict, key)? {
        Object::Name(n) => Some(n.as_slice()),
        _ => None,
    }
}

pub(crate) fn resolve_dict_int(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<i64> {
    match resolve_dict_entry(doc, dict, key)? {
        Object::Integer(i) => Some(*i),
        Object::Real(r) => Some(*r as i64),
        _ => None,
    }
}

fn obj_to_f32(o: &Object) -> Option<f32> {
    match o {
        Object::Real(r) => Some(*r),
        Object::Integer(i) => Some(*i as f32),
        _ => None,
    }
}

#[derive(Clone, Default)]
struct InheritedAttrs {
    ft: Option<Vec<u8>>,
    ff: u32,
    v: Option<Object>,
    dv: Option<Object>,
    opt: Vec<FormChoiceOption>,
    max_len: Option<usize>,
    da: Option<String>,
    q: Option<i64>,
    tu: Option<String>,
    parent_id: Option<ObjectId>,
}

fn apply_dict_inheritance(
    doc: &Document,
    dict: &Dictionary,
    inherited: &InheritedAttrs,
) -> InheritedAttrs {
    let mut next = inherited.clone();
    if let Some(ft) = resolve_dict_name(doc, dict, b"FT") {
        next.ft = Some(ft.to_vec());
    }
    if let Some(ff) = resolve_dict_int(doc, dict, b"Ff") {
        next.ff = ff as u32;
    }
    if let Some(v) = resolve_dict_entry(doc, dict, b"V") {
        next.v = Some(v.clone());
    }
    if let Some(dv) = resolve_dict_entry(doc, dict, b"DV") {
        next.dv = Some(dv.clone());
    }
    if let Ok(opt_obj) = dict.get(b"Opt") {
        let parsed = parse_opt_array(doc, opt_obj);
        if !parsed.is_empty() {
            next.opt = parsed;
        }
    }
    if let Some(ml) = resolve_dict_int(doc, dict, b"MaxLen") {
        if ml > 0 {
            next.max_len = Some(ml as usize);
        }
    }
    if let Some(da) = resolve_pdf_string(doc, dict, b"DA") {
        if !da.trim().is_empty() {
            next.da = Some(da);
        }
    }
    if let Some(q) = resolve_dict_int(doc, dict, b"Q") {
        next.q = Some(q);
    }
    if let Some(tu) = resolve_pdf_string(doc, dict, b"TU") {
        if !tu.trim().is_empty() {
            next.tu = Some(tu);
        }
    }
    next
}

pub fn extract_form_fields(doc: &Document, _pages: &[PdfPageMetrics]) -> Vec<PdfFormField> {
    let mut fields = Vec::new();
    let mut seen_widgets: HashSet<ObjectId> = HashSet::new();
    let mut visited_nodes: HashSet<ObjectId> = HashSet::new();

    // Build reverse map: widget ObjectId -> page_index from each page's /Annots array
    let mut widget_to_page: HashMap<ObjectId, usize> = HashMap::new();
    let mut page_oid_to_index: HashMap<ObjectId, usize> = HashMap::new();
    let mut page_annots_list: Vec<(usize, ObjectId)> = Vec::new();
    let mut inline_page_annots: Vec<(usize, usize, Dictionary)> = Vec::new();

    for (page_idx, (_, page_id)) in doc.get_pages().into_iter().enumerate() {
        page_oid_to_index.insert(page_id, page_idx);
        let Ok(page_dict) = doc.get_dictionary(page_id) else {
            continue;
        };
        let Some(annots) = resolve_dict_array(doc, page_dict, b"Annots") else {
            continue;
        };
        for (annot_idx, annot) in annots.iter().enumerate() {
            match annot {
                Object::Reference(aid) => {
                    widget_to_page.insert(*aid, page_idx);
                    page_annots_list.push((page_idx, *aid));
                }
                Object::Dictionary(d) => {
                    inline_page_annots.push((page_idx, annot_idx, d.clone()));
                }
                _ => {}
            }
        }
    }

    let mut root_inh = InheritedAttrs::default();

    if let Ok(catalog) = doc.catalog() {
        if let Some(af) = resolve_dict_dict(doc, catalog, b"AcroForm") {
            if let Some(da) = resolve_pdf_string(doc, af, b"DA") {
                if !da.trim().is_empty() {
                    root_inh.da = Some(da);
                }
            }
            if let Some(q) = resolve_dict_int(doc, af, b"Q") {
                root_inh.q = Some(q);
            }
            if let Some(top_fields) = resolve_dict_array(doc, af, b"Fields") {
                for (idx, item) in top_fields.iter().enumerate() {
                    match item {
                        Object::Reference(fid) => {
                            // If /AcroForm /Fields directly references a child widget that has
                            // a /Parent, resolve ancestor /Parent inheritance upward first.
                            let (start_prefix, start_inh) = doc
                                .get_dictionary(*fid)
                                .ok()
                                .filter(|d| d.has(b"Parent"))
                                .map(|d| resolve_parent_chain_inheritance(doc, Some(*fid), d, &root_inh))
                                .unwrap_or_else(|| (String::new(), root_inh.clone()));
                            walk_field(
                                doc,
                                *fid,
                                &start_prefix,
                                &start_inh,
                                idx,
                                &widget_to_page,
                                &page_oid_to_index,
                                &mut visited_nodes,
                                &mut seen_widgets,
                                &mut fields,
                                0,
                            );
                        }
                        Object::Dictionary(inline_dict) => {
                            let (start_prefix, start_inh) = if inline_dict.has(b"Parent") {
                                resolve_parent_chain_inheritance(doc, None, inline_dict, &root_inh)
                            } else {
                                (String::new(), root_inh.clone())
                            };
                            walk_inline_field(
                                doc,
                                inline_dict,
                                &start_prefix,
                                &start_inh,
                                idx,
                                &widget_to_page,
                                &page_oid_to_index,
                                &mut visited_nodes,
                                &mut seen_widgets,
                                &mut fields,
                                0,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    // Fallback scan: discover any widget annotations in page /Annots not linked under /AcroForm /Fields
    // (including merged fields omitting /Subtype /Widget when /FT is present).
    for (page_idx, aid) in page_annots_list {
        if seen_widgets.contains(&aid) {
            continue;
        }
        let Ok(dict) = doc.get_dictionary(aid) else {
            continue;
        };
        let is_widget = resolve_dict_name(doc, dict, b"Subtype") == Some(b"Widget")
            || dict.has(b"FT")
            || (dict.has(b"Parent") && dict.has(b"Rect"));
        if !is_widget {
            continue;
        }
        let (prefix, inh) = resolve_parent_chain_inheritance(doc, Some(aid), dict, &root_inh);
        emit_widget_field(
            doc,
            aid,
            dict,
            &prefix,
            &inh,
            0,
            Some(page_idx),
            &widget_to_page,
            &page_oid_to_index,
            &mut seen_widgets,
            &mut fields,
        );
    }

    // Also inspect any inline widget dictionaries inside page /Annots
    for (page_idx, annot_idx, dict) in inline_page_annots {
        let is_widget = resolve_dict_name(doc, &dict, b"Subtype") == Some(b"Widget")
            || dict.has(b"FT")
            || (dict.has(b"Parent") && dict.has(b"Rect"));
        if !is_widget {
            continue;
        }
        let synthetic_oid = (0, (annot_idx as u16).saturating_add(1));
        let (prefix, inh) = resolve_parent_chain_inheritance(doc, None, &dict, &root_inh);
        emit_widget_field(
            doc,
            synthetic_oid,
            &dict,
            &prefix,
            &inh,
            annot_idx,
            Some(page_idx),
            &widget_to_page,
            &page_oid_to_index,
            &mut seen_widgets,
            &mut fields,
        );
    }

    // Post-process mutually-exclusive checkbox groups and radio groups with duplicate on_states
    finalize_checkbox_groups(doc, &mut fields);
    finalize_radio_groups(&mut fields);

    fields
}

/// Walks upward along `/Parent` references from a widget or child field dictionary to compute
/// inherited attributes, hierarchical field name prefix, and the terminal `/V`-owning parent ID.
fn resolve_parent_chain_inheritance(
    doc: &Document,
    self_oid: Option<ObjectId>,
    dict: &Dictionary,
    root_inh: &InheritedAttrs,
) -> (String, InheritedAttrs) {
    let mut ancestors: Vec<ObjectId> = Vec::new();
    let mut guard: HashSet<ObjectId> = HashSet::new();
    if let Some(id) = self_oid {
        guard.insert(id);
    }

    let mut cur_parent = match dict.get(b"Parent").ok() {
        Some(Object::Reference(pid)) if guard.insert(*pid) => Some(*pid),
        _ => None,
    };

    for _ in 0..14 {
        let Some(pid) = cur_parent else {
            break;
        };
        ancestors.push(pid);
        cur_parent = doc
            .get_dictionary(pid)
            .ok()
            .and_then(|d| match d.get(b"Parent").ok() {
                Some(Object::Reference(next_pid)) if guard.insert(*next_pid) => Some(*next_pid),
                _ => None,
            });
    }
    ancestors.reverse();

    let mut inh = root_inh.clone();
    let mut prefix = String::new();
    let mut terminal_parent: Option<ObjectId> = None;
    for anc_id in ancestors {
        let Ok(anc_dict) = doc.get_dictionary(anc_id) else {
            continue;
        };
        if let Some(t) = resolve_pdf_string(doc, anc_dict, b"T") {
            if prefix.is_empty() {
                prefix = t;
            } else {
                prefix = format!("{prefix}.{t}");
            }
            terminal_parent = Some(anc_id);
        } else if terminal_parent.is_none() {
            terminal_parent = Some(anc_id);
        }
        inh = apply_dict_inheritance(doc, anc_dict, &inh);
    }

    let has_own_t = resolve_pdf_string(doc, dict, b"T").is_some();
    inh.parent_id = if has_own_t { None } else { terminal_parent };
    (prefix, inh)
}

fn finalize_checkbox_groups(doc: &Document, fields: &mut [PdfFormField]) {
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, f) in fields.iter().enumerate() {
        if f.field_type == FormFieldType::Checkbox {
            groups.entry(f.name.clone()).or_default().push(idx);
        }
    }

    for (_name, indices) in groups {
        if indices.len() < 2 {
            continue;
        }
        let distinct_states: HashSet<&str> = indices
            .iter()
            .filter_map(|&i| fields[i].on_state.as_deref())
            .collect();
        if distinct_states.len() < 2 {
            continue;
        }

        // Determine active state from parent /V or first checked kid /AS
        let mut active_state = String::from("Off");
        if let Some(pid) = fields[indices[0]].parent_object_id {
            if let Ok(pdict) = doc.get_dictionary(pid) {
                if let Some(v) = resolve_pdf_string(doc, pdict, b"V") {
                    if !v.is_empty() {
                        active_state = v;
                    }
                }
            }
        }
        if active_state.eq_ignore_ascii_case("Off") {
            for &i in &indices {
                if let Ok(wdict) = doc.get_dictionary(fields[i].object_id) {
                    if let Some(as_val) = resolve_pdf_string(doc, wdict, b"AS") {
                        if !as_val.eq_ignore_ascii_case("Off") && !as_val.is_empty() {
                            active_state = as_val;
                            break;
                        }
                    }
                }
            }
        }

        let mut default_state = String::from("Off");
        if let Some(pid) = fields[indices[0]].parent_object_id {
            if let Ok(pdict) = doc.get_dictionary(pid) {
                if let Some(dv) = resolve_pdf_string(doc, pdict, b"DV") {
                    if !dv.is_empty() {
                        default_state = dv;
                    }
                }
            }
        }

        for &i in &indices {
            fields[i].mutually_exclusive = true;
            fields[i].value = FormFieldValue::Choice(active_state.clone());
            fields[i].default_value = FormFieldValue::Choice(default_state.clone());
        }
    }
}

/// Disambiguates radio button kids sharing identical `/AP /N` on-state names (ISO 32000-1 §12.7.4.2.3
/// when `/Opt` is used across radio buttons with identical appearance keys like `/Yes`).
fn finalize_radio_groups(fields: &mut [PdfFormField]) {
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, f) in fields.iter().enumerate() {
        if f.field_type == FormFieldType::Radio {
            groups.entry(f.name.clone()).or_default().push(idx);
        }
    }

    for (_name, indices) in groups {
        if indices.len() < 2 {
            continue;
        }
        let distinct_states: HashSet<&str> = indices
            .iter()
            .filter_map(|&i| fields[i].on_state.as_deref())
            .collect();
        if distinct_states.len() < indices.len() {
            for (kid_pos, &field_idx) in indices.iter().enumerate() {
                let fallback = fields[field_idx]
                    .option_label
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| kid_pos.to_string());
                fields[field_idx].on_state = Some(fallback);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_field(
    doc: &Document,
    oid: ObjectId,
    prefix: &str,
    inherited: &InheritedAttrs,
    kid_index: usize,
    widget_to_page: &HashMap<ObjectId, usize>,
    page_oid_to_index: &HashMap<ObjectId, usize>,
    visited_nodes: &mut HashSet<ObjectId>,
    seen_widgets: &mut HashSet<ObjectId>,
    out: &mut Vec<PdfFormField>,
    depth: usize,
) {
    if depth > 14 || !visited_nodes.insert(oid) {
        return;
    }
    let Ok(dict) = doc.get_dictionary(oid) else {
        return;
    };

    let partial_name = resolve_pdf_string(doc, dict, b"T");
    let full_name = match (&partial_name, prefix.is_empty()) {
        (Some(t), true) => t.clone(),
        (Some(t), false) => format!("{prefix}.{t}"),
        (None, _) => prefix.to_string(),
    };

    let next_inh = apply_dict_inheritance(doc, dict, inherited);

    // Recurse into /Kids if present (supports both indirect references and inline kid dicts)
    if let Some(arr) = resolve_dict_array(doc, dict, b"Kids") {
        if !arr.is_empty() {
            for (child_idx, kid) in arr.iter().enumerate() {
                match kid {
                    Object::Reference(kid_oid) => {
                        let kid_has_own_t = doc
                            .get_dictionary(*kid_oid)
                            .ok()
                            .and_then(|kd| resolve_pdf_string(doc, kd, b"T"))
                            .is_some();
                        let mut child_inh = next_inh.clone();
                        // Only treat `oid` as the terminal `/V`-owning parent if the kid is a widget
                        // without its own `/T`. If the kid has its own `/T`, it is a separate sub-field.
                        child_inh.parent_id = if kid_has_own_t { None } else { Some(oid) };
                        walk_field(
                            doc,
                            *kid_oid,
                            &full_name,
                            &child_inh,
                            child_idx,
                            widget_to_page,
                            page_oid_to_index,
                            visited_nodes,
                            seen_widgets,
                            out,
                            depth + 1,
                        );
                    }
                    Object::Dictionary(kid_dict) => {
                        let kid_has_own_t = resolve_pdf_string(doc, kid_dict, b"T").is_some();
                        let mut child_inh = next_inh.clone();
                        child_inh.parent_id = if kid_has_own_t { None } else { Some(oid) };
                        walk_inline_field(
                            doc,
                            kid_dict,
                            &full_name,
                            &child_inh,
                            child_idx,
                            widget_to_page,
                            page_oid_to_index,
                            visited_nodes,
                            seen_widgets,
                            out,
                            depth + 1,
                        );
                    }
                    _ => {}
                }
            }
            // Only emit this node itself if it is ALSO a widget with /Rect
            if extract_rect(doc, dict).is_none() {
                return;
            }
        }
    }

    emit_widget_field(
        doc,
        oid,
        dict,
        prefix,
        inherited,
        kid_index,
        None,
        widget_to_page,
        page_oid_to_index,
        seen_widgets,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn walk_inline_field(
    doc: &Document,
    dict: &Dictionary,
    prefix: &str,
    inherited: &InheritedAttrs,
    kid_index: usize,
    widget_to_page: &HashMap<ObjectId, usize>,
    page_oid_to_index: &HashMap<ObjectId, usize>,
    visited_nodes: &mut HashSet<ObjectId>,
    seen_widgets: &mut HashSet<ObjectId>,
    out: &mut Vec<PdfFormField>,
    depth: usize,
) {
    if depth > 14 {
        return;
    }
    let partial_name = resolve_pdf_string(doc, dict, b"T");
    let full_name = match (&partial_name, prefix.is_empty()) {
        (Some(t), true) => t.clone(),
        (Some(t), false) => format!("{prefix}.{t}"),
        (None, _) => prefix.to_string(),
    };
    let next_inh = apply_dict_inheritance(doc, dict, inherited);

    if let Some(arr) = resolve_dict_array(doc, dict, b"Kids") {
        if !arr.is_empty() {
            for (child_idx, kid) in arr.iter().enumerate() {
                match kid {
                    Object::Reference(kid_oid) => {
                        walk_field(
                            doc,
                            *kid_oid,
                            &full_name,
                            &next_inh,
                            child_idx,
                            widget_to_page,
                            page_oid_to_index,
                            visited_nodes,
                            seen_widgets,
                            out,
                            depth + 1,
                        );
                    }
                    Object::Dictionary(kid_dict) => {
                        walk_inline_field(
                            doc,
                            kid_dict,
                            &full_name,
                            &next_inh,
                            child_idx,
                            widget_to_page,
                            page_oid_to_index,
                            visited_nodes,
                            seen_widgets,
                            out,
                            depth + 1,
                        );
                    }
                    _ => {}
                }
            }
            if extract_rect(doc, dict).is_none() {
                return;
            }
        }
    }

    let synthetic_oid = (0, (out.len() as u16).saturating_add(1));
    emit_widget_field(
        doc,
        synthetic_oid,
        dict,
        prefix,
        inherited,
        kid_index,
        None,
        widget_to_page,
        page_oid_to_index,
        seen_widgets,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_widget_field(
    doc: &Document,
    oid: ObjectId,
    dict: &Dictionary,
    prefix: &str,
    inherited: &InheritedAttrs,
    kid_index: usize,
    explicit_page_index: Option<usize>,
    widget_to_page: &HashMap<ObjectId, usize>,
    page_oid_to_index: &HashMap<ObjectId, usize>,
    seen_widgets: &mut HashSet<ObjectId>,
    out: &mut Vec<PdfFormField>,
) {
    let Some(rect) = extract_rect(doc, dict) else {
        return;
    };
    if oid.0 != 0 && seen_widgets.contains(&oid) {
        return;
    }

    let partial_name = resolve_pdf_string(doc, dict, b"T");
    let full_name = match (&partial_name, prefix.is_empty()) {
        (Some(t), true) => t.clone(),
        (Some(t), false) => format!("{prefix}.{t}"),
        (None, _) => prefix.to_string(),
    };
    let eff = apply_dict_inheritance(doc, dict, inherited);

    let page_index = explicit_page_index
        .or_else(|| widget_to_page.get(&oid).copied())
        .or_else(|| {
            dict.get(b"P").ok().and_then(|o| match o {
                Object::Reference(pid) => page_oid_to_index.get(pid).copied(),
                _ => None,
            })
        })
        .unwrap_or(0);

    let ft = eff.ft.as_deref().unwrap_or(b"");
    let ff = eff.ff;
    let read_only = (ff & 1) != 0;
    let required = (ff & 2) != 0;
    let multiline = (ff & (1 << 12)) != 0;
    let password = (ff & (1 << 13)) != 0;
    let no_toggle_to_off = (ff & (1 << 14)) != 0;
    let editable = (ff & (1 << 18)) != 0;
    let multi_select = (ff & (1 << 21)) != 0;
    let file_select = (ff & (1 << 20)) != 0;
    let comb = (ff & (1 << 24)) != 0
        && eff.max_len.is_some()
        && !multiline
        && !password
        && !file_select;

    // Annotation flags /F: bit 1 (1) Invisible, bit 2 (2) Hidden, bit 6 (32) NoView
    let annot_flags = resolve_dict_int(doc, dict, b"F").unwrap_or(0) as u32;
    let hidden = (annot_flags & (1 | 2 | 32)) != 0;

    let field_type = match ft {
        b"Tx" => FormFieldType::Text,
        b"Sig" => FormFieldType::Signature,
        b"Ch" => {
            if (ff & (1 << 17)) != 0 {
                FormFieldType::Dropdown
            } else {
                FormFieldType::Listbox
            }
        }
        b"Btn" => {
            if (ff & (1 << 16)) != 0 {
                FormFieldType::Button
            } else if (ff & (1 << 15)) != 0 {
                FormFieldType::Radio
            } else {
                FormFieldType::Checkbox
            }
        }
        _ => {
            // Lenient fallback for non-compliant widgets that omit /FT:
            // infer type from /Opt, /AP /N state map, or text attributes when /T is present.
            if !full_name.is_empty() {
                if !eff.opt.is_empty() {
                    FormFieldType::Dropdown
                } else if resolve_dict_dict(doc, dict, b"AP")
                    .and_then(|ap| resolve_dict_dict(doc, ap, b"N"))
                    .is_some()
                {
                    FormFieldType::Checkbox
                } else if eff.da.is_some()
                    || eff.max_len.is_some()
                    || matches!(eff.v, Some(Object::String(_, _)))
                {
                    FormFieldType::Text
                } else {
                    return;
                }
            } else {
                return;
            }
        }
    };

    if oid.0 != 0 {
        seen_widgets.insert(oid);
    }

    let option_label = if matches!(field_type, FormFieldType::Checkbox | FormFieldType::Radio) {
        eff.opt.get(kid_index).map(|o| o.label.clone())
    } else {
        None
    };

    let on_state = if matches!(field_type, FormFieldType::Checkbox | FormFieldType::Radio) {
        Some(detect_on_state(doc, dict, field_type, kid_index, &eff))
    } else {
        None
    };

    let effective_v = eff.v.as_ref().or(eff.dv.as_ref());
    let value = extract_field_value(doc, dict, field_type, multi_select, effective_v);
    let default_value = extract_field_value(doc, dict, field_type, multi_select, eff.dv.as_ref());

    let alignment = match eff.q.unwrap_or(0) {
        1 => TextFieldAlign::Center,
        2 => TextFieldAlign::Right,
        _ => TextFieldAlign::Left,
    };

    let parsed_da = eff.da.as_deref().map(parse_da);
    let font_size = parsed_da.as_ref().and_then(|d| d.font_size);

    let choice_options = if matches!(field_type, FormFieldType::Dropdown | FormFieldType::Listbox) {
        eff.opt
    } else {
        Vec::new()
    };
    let options = choice_options.iter().map(|o| o.label.clone()).collect();

    let id = format!("field-{}-{}-{}", oid.0, oid.1, out.len());
    out.push(PdfFormField {
        id,
        object_id: oid,
        parent_object_id: eff.parent_id,
        name: if full_name.is_empty() {
            format!("Field_{}", oid.0)
        } else {
            full_name
        },
        tooltip: eff.tu,
        field_type,
        page_index,
        rect,
        value,
        default_value,
        options,
        choice_options,
        on_state,
        option_label,
        multiline,
        password,
        comb,
        editable,
        multi_select,
        mutually_exclusive: false,
        no_toggle_to_off,
        read_only,
        required,
        hidden,
        max_len: eff.max_len,
        alignment,
        font_size,
    });
}

fn extract_field_value(
    doc: &Document,
    widget_dict: &Dictionary,
    field_type: FormFieldType,
    multi_select: bool,
    v_obj: Option<&Object>,
) -> FormFieldValue {
    match field_type {
        FormFieldType::Text => {
            let s = v_obj.and_then(pdf_object_to_string).unwrap_or_default();
            FormFieldValue::Text(s)
        }
        FormFieldType::Dropdown => {
            let s = v_obj.and_then(pdf_object_to_string).unwrap_or_default();
            FormFieldValue::Choice(s)
        }
        FormFieldType::Listbox => {
            if multi_select {
                let vals = match v_obj {
                    Some(Object::Array(arr)) => arr
                        .iter()
                        .filter_map(|item| resolve_object(doc, item))
                        .filter_map(pdf_object_to_string)
                        .collect(),
                    Some(other) => pdf_object_to_string(other)
                        .filter(|s| !s.is_empty())
                        .into_iter()
                        .collect(),
                    None => Vec::new(),
                };
                FormFieldValue::MultiChoice(vals)
            } else {
                let s = match v_obj {
                    Some(Object::Array(arr)) => arr
                        .first()
                        .and_then(|item| resolve_object(doc, item))
                        .and_then(pdf_object_to_string)
                        .unwrap_or_default(),
                    Some(other) => pdf_object_to_string(other).unwrap_or_default(),
                    None => String::new(),
                };
                FormFieldValue::Choice(s)
            }
        }
        FormFieldType::Checkbox => {
            let current = v_obj
                .and_then(pdf_object_to_string)
                .or_else(|| resolve_pdf_string(doc, widget_dict, b"AS"))
                .unwrap_or_else(|| "Off".into());
            FormFieldValue::Bool(!current.eq_ignore_ascii_case("Off") && !current.is_empty())
        }
        FormFieldType::Radio => {
            let current = v_obj
                .and_then(pdf_object_to_string)
                .or_else(|| resolve_pdf_string(doc, widget_dict, b"AS"))
                .unwrap_or_else(|| "Off".into());
            FormFieldValue::Choice(current)
        }
        FormFieldType::Signature | FormFieldType::Button => FormFieldValue::None,
    }
}

fn parse_opt_array(doc: &Document, obj: &Object) -> Vec<FormChoiceOption> {
    let Some(Object::Array(arr)) = resolve_object(doc, obj) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in arr {
        let Some(resolved) = resolve_object(doc, entry) else {
            continue;
        };
        match resolved {
            Object::Array(pair) => {
                // ISO 32000-1 §12.7.4.4: [exportVal, displayVal]
                let export_val = pair
                    .first()
                    .and_then(|o| resolve_object(doc, o))
                    .and_then(pdf_object_to_string);
                let display_val = pair
                    .get(1)
                    .and_then(|o| resolve_object(doc, o))
                    .and_then(pdf_object_to_string);
                match (export_val, display_val) {
                    (Some(exp), Some(disp)) => out.push(FormChoiceOption {
                        export_value: exp,
                        label: disp,
                    }),
                    (Some(s), None) | (None, Some(s)) => out.push(FormChoiceOption {
                        export_value: s.clone(),
                        label: s,
                    }),
                    (None, None) => {}
                }
            }
            other => {
                if let Some(s) = pdf_object_to_string(other) {
                    out.push(FormChoiceOption {
                        export_value: s.clone(),
                        label: s,
                    });
                }
            }
        }
    }
    out
}

fn detect_on_state(
    doc: &Document,
    widget_dict: &Dictionary,
    field_type: FormFieldType,
    kid_index: usize,
    eff: &InheritedAttrs,
) -> String {
    if let Some(ap_dict) = resolve_dict_dict(doc, widget_dict, b"AP") {
        if let Some(n_dict) = resolve_dict_dict(doc, ap_dict, b"N") {
            for (k, _) in n_dict.iter() {
                if !k.eq_ignore_ascii_case(b"Off") {
                    return String::from_utf8_lossy(k).into_owned();
                }
            }
        }
    }
    if let Some(as_str) = resolve_pdf_string(doc, widget_dict, b"AS") {
        if !as_str.eq_ignore_ascii_case("Off") && !as_str.is_empty() {
            return as_str;
        }
    }
    if field_type == FormFieldType::Checkbox {
        if let Some(v_str) = eff.v.as_ref().and_then(pdf_object_to_string) {
            if !v_str.eq_ignore_ascii_case("Off") && !v_str.is_empty() {
                return v_str;
            }
        }
    }
    if let Some(opt) = eff.opt.get(kid_index) {
        if !opt.export_value.is_empty() {
            return opt.export_value.clone();
        }
    }
    if field_type == FormFieldType::Radio {
        format!("Choice{}", kid_index + 1)
    } else {
        "Yes".into()
    }
}

pub(crate) fn extract_rect(doc: &Document, dict: &Dictionary) -> Option<[f32; 4]> {
    let arr = resolve_dict_array(doc, dict, b"Rect")?;
    if arr.len() < 4 {
        return None;
    }
    Some([
        obj_to_f32(resolve_object(doc, &arr[0])?)?,
        obj_to_f32(resolve_object(doc, &arr[1])?)?,
        obj_to_f32(resolve_object(doc, &arr[2])?)?,
        obj_to_f32(resolve_object(doc, &arr[3])?)?,
    ])
}

#[derive(Debug, Clone)]
struct ParsedDa {
    font_key: StandardFont,
    font_size: Option<f32>,
    color_ops: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum StandardFont {
    Helvetica,
    HelveticaBold,
    HelveticaOblique,
    HelveticaBoldOblique,
    TimesRoman,
    TimesBold,
    TimesItalic,
    Courier,
    CourierBold,
}

impl StandardFont {
    fn resource_name(self) -> &'static str {
        match self {
            StandardFont::Helvetica => "Helv",
            StandardFont::HelveticaBold => "HelvB",
            StandardFont::HelveticaOblique => "HelvI",
            StandardFont::HelveticaBoldOblique => "HelvBI",
            StandardFont::TimesRoman => "TiRo",
            StandardFont::TimesBold => "TiBo",
            StandardFont::TimesItalic => "TiIt",
            StandardFont::Courier => "Cour",
            StandardFont::CourierBold => "CourB",
        }
    }

    fn base_font_name(self) -> &'static str {
        match self {
            StandardFont::Helvetica => "Helvetica",
            StandardFont::HelveticaBold => "Helvetica-Bold",
            StandardFont::HelveticaOblique => "Helvetica-Oblique",
            StandardFont::HelveticaBoldOblique => "Helvetica-BoldOblique",
            StandardFont::TimesRoman => "Times-Roman",
            StandardFont::TimesBold => "Times-Bold",
            StandardFont::TimesItalic => "Times-Italic",
            StandardFont::Courier => "Courier",
            StandardFont::CourierBold => "Courier-Bold",
        }
    }

    fn is_monospace(self) -> bool {
        matches!(self, StandardFont::Courier | StandardFont::CourierBold)
    }

    fn from_pdf_font_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        let bold = lower.contains("bold") || lower.ends_with("bo") || lower.ends_with("bd");
        let italic =
            lower.contains("italic") || lower.contains("oblique") || lower.ends_with("it");
        if lower.contains("cour") || lower.contains("mono") {
            if bold {
                StandardFont::CourierBold
            } else {
                StandardFont::Courier
            }
        } else if lower.contains("time") || lower.starts_with("ti") || lower.contains("serif") {
            if bold {
                StandardFont::TimesBold
            } else if italic {
                StandardFont::TimesItalic
            } else {
                StandardFont::TimesRoman
            }
        } else if bold && italic {
            StandardFont::HelveticaBoldOblique
        } else if bold {
            StandardFont::HelveticaBold
        } else if italic {
            StandardFont::HelveticaOblique
        } else {
            StandardFont::Helvetica
        }
    }
}

fn parse_da(da: &str) -> ParsedDa {
    let tokens: Vec<&str> = da.split_whitespace().collect();
    let mut font_key = StandardFont::Helvetica;
    let mut font_size: Option<f32> = None;
    let mut color_ops: Option<String> = None;

    for i in 0..tokens.len() {
        match tokens[i] {
            "Tf" if i >= 2 => {
                if let Ok(sz) = tokens[i - 1].parse::<f32>() {
                    if sz > 0.0 {
                        font_size = Some(sz);
                    }
                }
                if let Some(fname) = tokens[i - 2].strip_prefix('/') {
                    font_key = StandardFont::from_pdf_font_name(fname);
                }
            }
            "g" if i >= 1 => {
                if let Ok(v) = tokens[i - 1].parse::<f32>() {
                    color_ops = Some(format!("{:.3} g", v.clamp(0.0, 1.0)));
                }
            }
            "rg" if i >= 3 => {
                if let (Ok(r), Ok(g), Ok(b)) = (
                    tokens[i - 3].parse::<f32>(),
                    tokens[i - 2].parse::<f32>(),
                    tokens[i - 1].parse::<f32>(),
                ) {
                    color_ops = Some(format!(
                        "{:.3} {:.3} {:.3} rg",
                        r.clamp(0.0, 1.0),
                        g.clamp(0.0, 1.0),
                        b.clamp(0.0, 1.0)
                    ));
                }
            }
            "k" if i >= 4 => {
                if let (Ok(c), Ok(m), Ok(y), Ok(k)) = (
                    tokens[i - 4].parse::<f32>(),
                    tokens[i - 3].parse::<f32>(),
                    tokens[i - 2].parse::<f32>(),
                    tokens[i - 1].parse::<f32>(),
                ) {
                    color_ops = Some(format!(
                        "{:.3} {:.3} {:.3} {:.3} k",
                        c.clamp(0.0, 1.0),
                        m.clamp(0.0, 1.0),
                        y.clamp(0.0, 1.0),
                        k.clamp(0.0, 1.0)
                    ));
                }
            }
            _ => {}
        }
    }

    ParsedDa {
        font_key,
        font_size,
        color_ops: color_ops.unwrap_or_else(|| "0 0 0 rg".into()),
    }
}

#[derive(Default)]
struct WidgetAppearanceStyle {
    rotation: i32,
    caption: Option<String>,
    bg_ops: Option<String>,
    bc_ops: Option<String>,
    border_width: f32,
}

fn extract_widget_style(doc: &Document, widget_dict: &Dictionary) -> WidgetAppearanceStyle {
    let mut style = WidgetAppearanceStyle {
        rotation: 0,
        caption: None,
        bg_ops: None,
        bc_ops: None,
        border_width: 1.0,
    };

    if let Some(bs) = resolve_dict_dict(doc, widget_dict, b"BS") {
        if let Some(w) = resolve_dict_entry(doc, bs, b"W").and_then(obj_to_f32) {
            style.border_width = w.max(0.0);
        }
    } else if let Some(border) = resolve_dict_array(doc, widget_dict, b"Border") {
        if border.len() >= 3 {
            if let Some(w) = resolve_object(doc, &border[2]).and_then(obj_to_f32) {
                style.border_width = w.max(0.0);
            }
        }
    }

    if let Some(mk) = resolve_dict_dict(doc, widget_dict, b"MK") {
        if let Some(r) = resolve_dict_int(doc, mk, b"R") {
            style.rotation = (r as i32).rem_euclid(360);
        }
        style.caption = resolve_pdf_string(doc, mk, b"CA");
        style.bg_ops = parse_color_array_ops(doc, mk, b"BG", false);
        style.bc_ops = parse_color_array_ops(doc, mk, b"BC", true);
    }

    style
}

fn parse_color_array_ops(
    doc: &Document,
    dict: &Dictionary,
    key: &[u8],
    stroke: bool,
) -> Option<String> {
    let arr = resolve_dict_array(doc, dict, key)?;
    let nums: Vec<f32> = arr
        .iter()
        .filter_map(|o| resolve_object(doc, o).and_then(obj_to_f32))
        .map(|v| v.clamp(0.0, 1.0))
        .collect();
    match nums.as_slice() {
        [g] => Some(format!("{g:.3} {}", if stroke { "G" } else { "g" })),
        [r, g, b] => Some(format!(
            "{r:.3} {g:.3} {b:.3} {}",
            if stroke { "RG" } else { "rg" }
        )),
        [c, m, y, k] => Some(format!(
            "{c:.3} {m:.3} {y:.3} {k:.3} {}",
            if stroke { "K" } else { "k" }
        )),
        _ => None,
    }
}

fn resolve_inherited_da(doc: &Document, field: &PdfFormField) -> ParsedDa {
    // Check widget -> parent -> AcroForm /DA
    if let Ok(w) = doc.get_dictionary(field.object_id) {
        if let Some(da) = resolve_pdf_string(doc, w, b"DA") {
            if !da.trim().is_empty() {
                return parse_da(&da);
            }
        }
    }
    if let Some(pid) = field.parent_object_id {
        if let Ok(p) = doc.get_dictionary(pid) {
            if let Some(da) = resolve_pdf_string(doc, p, b"DA") {
                if !da.trim().is_empty() {
                    return parse_da(&da);
                }
            }
        }
    }
    if let Ok(cat) = doc.catalog() {
        if let Some(af) = resolve_dict_dict(doc, cat, b"AcroForm") {
            if let Some(da) = resolve_pdf_string(doc, af, b"DA") {
                if !da.trim().is_empty() {
                    return parse_da(&da);
                }
            }
        }
    }
    parse_da("")
}

/// Returns true if the widget already has a non-empty `/AP /N/<on_name>` appearance stream
/// so we can preserve original form graphics (custom checkmarks, X marks, radio styling).
fn has_non_empty_on_appearance(doc: &Document, widget_dict: &Dictionary, on_name: &str) -> bool {
    let Some(ap_dict) = resolve_dict_dict(doc, widget_dict, b"AP") else {
        return false;
    };
    let Some(n_dict) = resolve_dict_dict(doc, ap_dict, b"N") else {
        return false;
    };
    let Some(Object::Stream(stream)) = resolve_dict_entry(doc, n_dict, on_name.as_bytes()) else {
        return false;
    };
    if stream.content.is_empty() {
        return false;
    }
    match stream.decompressed_content() {
        Ok(bytes) => bytes.iter().any(|b| !b.is_ascii_whitespace()),
        Err(_) => stream.content.iter().any(|b| !b.is_ascii_whitespace()),
    }
}

struct FontAllocator {
    next_obj_num: u32,
    allocated_std: HashMap<StandardFont, u32>,
    zadb_id: Option<u32>,
    objects: BTreeMap<u32, (u16, Object)>,
}

impl FontAllocator {
    fn new(next_obj_num: u32) -> Self {
        Self {
            next_obj_num,
            allocated_std: HashMap::new(),
            zadb_id: None,
            objects: BTreeMap::new(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_obj_num;
        self.next_obj_num += 1;
        id
    }

    fn ensure_std_font(&mut self, font: StandardFont) -> u32 {
        if let Some(&id) = self.allocated_std.get(&font) {
            return id;
        }
        let id = self.alloc_id();
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"Font".to_vec()));
        dict.set("Subtype", Object::Name(b"Type1".to_vec()));
        dict.set(
            "BaseFont",
            Object::Name(font.base_font_name().as_bytes().to_vec()),
        );
        dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        self.objects.insert(id, (0, Object::Dictionary(dict)));
        self.allocated_std.insert(font, id);
        id
    }

    fn ensure_zadb(&mut self) -> u32 {
        if let Some(id) = self.zadb_id {
            return id;
        }
        let id = self.alloc_id();
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"Font".to_vec()));
        dict.set("Subtype", Object::Name(b"Type1".to_vec()));
        dict.set("BaseFont", Object::Name(b"ZapfDingbats".to_vec()));
        self.objects.insert(id, (0, Object::Dictionary(dict)));
        self.zadb_id = Some(id);
        id
    }
}

/// Exports a PDF with form updates in either Incremental (editable, signature-preserving)
/// or Flattened (baked non-editable) mode.
pub fn export_pdf_with_mode(
    raw_pdf: &[u8],
    updates: &[FormFieldUpdate],
    mode: PdfExportMode,
) -> Result<Vec<u8>, PdfError> {
    match mode {
        PdfExportMode::Incremental => apply_form_updates(raw_pdf, updates),
        PdfExportMode::Flattened => flatten_form_pdf(raw_pdf, updates),
    }
}

pub(crate) fn has_visible_acroform_fields(fields: &[PdfFormField]) -> bool {
    fields
        .iter()
        .any(|f| f.field_type != FormFieldType::Signature && !f.hidden)
}

pub(crate) fn next_available_obj_num(doc: &Document) -> u32 {
    let trailer_size = doc
        .trailer
        .get(b"Size")
        .ok()
        .and_then(|o| o.as_i64().ok())
        .map(|s| s.max(0) as u32)
        .unwrap_or(0);
    let max_existing_id = doc
        .max_id
        .max(doc.objects.keys().map(|(id, _)| *id).max().unwrap_or(0))
        .max(trailer_size.saturating_sub(1));
    max_existing_id + 1
}

/// Applies AcroForm or Dynamic XFA field updates as a spec-compliant PDF incremental update
/// appended after the original `%%EOF`. Preserves all original bytes untouched, supports
/// owner-encrypted PDFs with empty user password, and regenerates crisp `/AP /N` appearance
/// streams (for AcroForm) or updated `<xfa:datasets>` XML streams (for Dynamic XFA).
pub fn apply_form_updates(
    raw_pdf: &[u8],
    updates: &[FormFieldUpdate],
) -> Result<Vec<u8>, PdfError> {
    if updates.is_empty() {
        return Ok(raw_pdf.to_vec());
    }

    let doc = load_pdf_document(raw_pdf)?;
    let pages = extract_page_metrics(&doc);
    let fields = extract_form_fields(&doc, &pages);

    if !has_visible_acroform_fields(&fields) && crate::xfa::has_xfa(&doc) {
        return crate::xfa::apply_xfa_updates(raw_pdf, &doc, updates);
    }

    let mut update_map: HashMap<&str, &FormFieldValue> = HashMap::new();
    for u in updates {
        update_map.insert(u.field_name.as_str(), &u.value);
    }

    let mut fonts = FontAllocator::new(next_available_obj_num(&doc));
    let mut new_objects: BTreeMap<u32, (u16, Object)> = BTreeMap::new();
    let mut updated_parents: HashMap<ObjectId, Dictionary> = HashMap::new();
    let mut any_field_updated = false;

    for field in &fields {
        let Some(new_val) = update_map.get(field.name.as_str()) else {
            continue;
        };
        if field.read_only
            || field.field_type == FormFieldType::Signature
            || field.object_id.0 == 0
        {
            continue;
        }

        let Ok(mut widget_dict) = doc.get_dictionary(field.object_id).cloned() else {
            continue;
        };

        let width = (field.rect[2] - field.rect[0]).abs().max(4.0);
        let height = (field.rect[3] - field.rect[1]).abs().max(4.0);
        let da = resolve_inherited_da(&doc, field);
        let style = extract_widget_style(&doc, &widget_dict);

        match (field.field_type, *new_val) {
            (FormFieldType::Text, FormFieldValue::Text(s)) => {
                any_field_updated = true;
                let pdf_str = encode_pdf_text_string(s);
                if let Some(pid) = field.parent_object_id {
                    let parent = updated_parents
                        .entry(pid)
                        .or_insert_with(|| doc.get_dictionary(pid).cloned().unwrap_or_default());
                    parent.set("V", pdf_str);
                } else {
                    widget_dict.set("V", pdf_str);
                }

                let font_id = fonts.ensure_std_font(da.font_key);
                let ap_id = fonts.alloc_id();
                let stream_obj = build_text_appearance_object(
                    s,
                    width,
                    height,
                    field.multiline,
                    field.password,
                    field.comb,
                    field.max_len,
                    field.alignment,
                    &da,
                    &style,
                    font_id,
                );
                new_objects.insert(ap_id, (0, stream_obj));

                let mut ap = Dictionary::new();
                ap.set("N", Object::Reference((ap_id, 0)));
                widget_dict.set("AP", Object::Dictionary(ap));
                new_objects.insert(
                    field.object_id.0,
                    (field.object_id.1, Object::Dictionary(widget_dict)),
                );
            }
            (FormFieldType::Dropdown, FormFieldValue::Choice(s)) => {
                any_field_updated = true;
                let (export_val, display_label, matched_idx) =
                    resolve_choice_selection(&field.choice_options, s);
                let pdf_str = encode_pdf_text_string(&export_val);
                let indices_obj = matched_idx
                    .map(|idx| Object::Array(vec![Object::Integer(idx as i64)]));

                if let Some(pid) = field.parent_object_id {
                    let parent = updated_parents
                        .entry(pid)
                        .or_insert_with(|| doc.get_dictionary(pid).cloned().unwrap_or_default());
                    parent.set("V", pdf_str);
                    if let Some(idx_arr) = indices_obj {
                        parent.set("I", idx_arr);
                    } else {
                        parent.remove(b"I");
                    }
                } else {
                    widget_dict.set("V", pdf_str);
                    if let Some(idx_arr) = indices_obj {
                        widget_dict.set("I", idx_arr);
                    } else {
                        widget_dict.remove(b"I");
                    }
                }

                let font_id = fonts.ensure_std_font(da.font_key);
                let ap_id = fonts.alloc_id();
                let stream_obj = build_text_appearance_object(
                    &display_label,
                    width,
                    height,
                    false,
                    false,
                    false,
                    None,
                    field.alignment,
                    &da,
                    &style,
                    font_id,
                );
                new_objects.insert(ap_id, (0, stream_obj));

                let mut ap = Dictionary::new();
                ap.set("N", Object::Reference((ap_id, 0)));
                widget_dict.set("AP", Object::Dictionary(ap));
                new_objects.insert(
                    field.object_id.0,
                    (field.object_id.1, Object::Dictionary(widget_dict)),
                );
            }
            (FormFieldType::Listbox, FormFieldValue::Choice(s)) => {
                any_field_updated = true;
                let (export_val, _display_label, matched_idx) =
                    resolve_choice_selection(&field.choice_options, s);
                let pdf_str = encode_pdf_text_string(&export_val);
                let indices_obj = matched_idx
                    .map(|idx| Object::Array(vec![Object::Integer(idx as i64)]));

                if let Some(pid) = field.parent_object_id {
                    let parent = updated_parents
                        .entry(pid)
                        .or_insert_with(|| doc.get_dictionary(pid).cloned().unwrap_or_default());
                    parent.set("V", pdf_str);
                    if let Some(idx_arr) = indices_obj {
                        parent.set("I", idx_arr);
                    } else {
                        parent.remove(b"I");
                    }
                } else {
                    widget_dict.set("V", pdf_str);
                    if let Some(idx_arr) = indices_obj {
                        widget_dict.set("I", idx_arr);
                    } else {
                        widget_dict.remove(b"I");
                    }
                }

                let selected_set: Vec<String> = if export_val.is_empty() {
                    Vec::new()
                } else {
                    vec![export_val]
                };
                let font_id = fonts.ensure_std_font(da.font_key);
                let ap_id = fonts.alloc_id();
                let stream_obj = build_listbox_appearance_object(
                    &field.choice_options,
                    &selected_set,
                    width,
                    height,
                    &da,
                    &style,
                    font_id,
                );
                new_objects.insert(ap_id, (0, stream_obj));

                let mut ap = Dictionary::new();
                ap.set("N", Object::Reference((ap_id, 0)));
                widget_dict.set("AP", Object::Dictionary(ap));
                new_objects.insert(
                    field.object_id.0,
                    (field.object_id.1, Object::Dictionary(widget_dict)),
                );
            }
            (FormFieldType::Listbox, FormFieldValue::MultiChoice(selected)) => {
                any_field_updated = true;
                let mut export_vals: Vec<String> = Vec::new();
                let mut indices: Vec<i64> = Vec::new();
                for sel in selected {
                    let (exp, _disp, idx) = resolve_choice_selection(&field.choice_options, sel);
                    if !export_vals.contains(&exp) {
                        export_vals.push(exp);
                    }
                    if let Some(i) = idx {
                        if !indices.contains(&(i as i64)) {
                            indices.push(i as i64);
                        }
                    }
                }
                indices.sort_unstable();
                let v_arr = Object::Array(
                    export_vals
                        .iter()
                        .map(|s| encode_pdf_text_string(s))
                        .collect(),
                );
                let i_arr = Object::Array(indices.into_iter().map(Object::Integer).collect());

                if let Some(pid) = field.parent_object_id {
                    let parent = updated_parents
                        .entry(pid)
                        .or_insert_with(|| doc.get_dictionary(pid).cloned().unwrap_or_default());
                    parent.set("V", v_arr);
                    parent.set("I", i_arr);
                } else {
                    widget_dict.set("V", v_arr);
                    widget_dict.set("I", i_arr);
                }

                let font_id = fonts.ensure_std_font(da.font_key);
                let ap_id = fonts.alloc_id();
                let stream_obj = build_listbox_appearance_object(
                    &field.choice_options,
                    &export_vals,
                    width,
                    height,
                    &da,
                    &style,
                    font_id,
                );
                new_objects.insert(ap_id, (0, stream_obj));

                let mut ap = Dictionary::new();
                ap.set("N", Object::Reference((ap_id, 0)));
                widget_dict.set("AP", Object::Dictionary(ap));
                new_objects.insert(
                    field.object_id.0,
                    (field.object_id.1, Object::Dictionary(widget_dict)),
                );
            }
            (FormFieldType::Checkbox, FormFieldValue::Bool(checked)) => {
                any_field_updated = true;
                let on_name = field.on_state.as_deref().unwrap_or("Yes");
                let state_name = if *checked { on_name } else { "Off" };

                if let Some(pid) = field.parent_object_id {
                    let parent = updated_parents
                        .entry(pid)
                        .or_insert_with(|| doc.get_dictionary(pid).cloned().unwrap_or_default());
                    parent.set("V", Object::Name(state_name.as_bytes().to_vec()));
                } else {
                    widget_dict.set("V", Object::Name(state_name.as_bytes().to_vec()));
                }
                widget_dict.set("AS", Object::Name(state_name.as_bytes().to_vec()));

                if !has_non_empty_on_appearance(&doc, &widget_dict, on_name) {
                    let zadb_id = fonts.ensure_zadb();
                    let on_ap_id = fonts.alloc_id();
                    new_objects.insert(
                        on_ap_id,
                        (
                            0,
                            build_checkbox_appearance_object(true, width, height, &style, zadb_id),
                        ),
                    );
                    let off_ap_id = fonts.alloc_id();
                    new_objects.insert(
                        off_ap_id,
                        (
                            0,
                            build_checkbox_appearance_object(false, width, height, &style, zadb_id),
                        ),
                    );

                    let mut n_dict = Dictionary::new();
                    n_dict.set(on_name.as_bytes(), Object::Reference((on_ap_id, 0)));
                    n_dict.set(b"Off", Object::Reference((off_ap_id, 0)));
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Dictionary(n_dict));
                    widget_dict.set("AP", Object::Dictionary(ap));
                }

                new_objects.insert(
                    field.object_id.0,
                    (field.object_id.1, Object::Dictionary(widget_dict)),
                );
            }
            (FormFieldType::Checkbox, FormFieldValue::Choice(selected)) => {
                // Mutually-exclusive checkbox group
                any_field_updated = true;
                let on_name = field.on_state.as_deref().unwrap_or("Yes");
                let is_selected = selected == on_name && !selected.eq_ignore_ascii_case("Off");
                let state_name = if is_selected { on_name } else { "Off" };
                let parent_state = if selected.is_empty() { "Off" } else { selected.as_str() };

                if let Some(pid) = field.parent_object_id {
                    let parent = updated_parents
                        .entry(pid)
                        .or_insert_with(|| doc.get_dictionary(pid).cloned().unwrap_or_default());
                    parent.set("V", Object::Name(parent_state.as_bytes().to_vec()));
                } else {
                    widget_dict.set("V", Object::Name(state_name.as_bytes().to_vec()));
                }
                widget_dict.set("AS", Object::Name(state_name.as_bytes().to_vec()));

                if !has_non_empty_on_appearance(&doc, &widget_dict, on_name) {
                    let zadb_id = fonts.ensure_zadb();
                    let on_ap_id = fonts.alloc_id();
                    new_objects.insert(
                        on_ap_id,
                        (
                            0,
                            build_checkbox_appearance_object(true, width, height, &style, zadb_id),
                        ),
                    );
                    let off_ap_id = fonts.alloc_id();
                    new_objects.insert(
                        off_ap_id,
                        (
                            0,
                            build_checkbox_appearance_object(false, width, height, &style, zadb_id),
                        ),
                    );

                    let mut n_dict = Dictionary::new();
                    n_dict.set(on_name.as_bytes(), Object::Reference((on_ap_id, 0)));
                    n_dict.set(b"Off", Object::Reference((off_ap_id, 0)));
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Dictionary(n_dict));
                    widget_dict.set("AP", Object::Dictionary(ap));
                }

                new_objects.insert(
                    field.object_id.0,
                    (field.object_id.1, Object::Dictionary(widget_dict)),
                );
            }
            (FormFieldType::Radio, FormFieldValue::Choice(selected)) => {
                any_field_updated = true;
                let on_name = field.on_state.as_deref().unwrap_or("Yes");
                let is_selected = selected == on_name && !selected.eq_ignore_ascii_case("Off");
                let state_name = if is_selected { on_name } else { "Off" };
                let parent_state = if selected.is_empty() { "Off" } else { selected.as_str() };

                if let Some(pid) = field.parent_object_id {
                    let parent = updated_parents
                        .entry(pid)
                        .or_insert_with(|| doc.get_dictionary(pid).cloned().unwrap_or_default());
                    parent.set("V", Object::Name(parent_state.as_bytes().to_vec()));
                } else {
                    widget_dict.set("V", Object::Name(state_name.as_bytes().to_vec()));
                }
                widget_dict.set("AS", Object::Name(state_name.as_bytes().to_vec()));

                if !has_non_empty_on_appearance(&doc, &widget_dict, on_name) {
                    let on_ap_id = fonts.alloc_id();
                    new_objects.insert(
                        on_ap_id,
                        (0, build_radio_appearance_object(true, width, height, &style)),
                    );
                    let off_ap_id = fonts.alloc_id();
                    new_objects.insert(
                        off_ap_id,
                        (
                            0,
                            build_radio_appearance_object(false, width, height, &style),
                        ),
                    );

                    let mut n_dict = Dictionary::new();
                    n_dict.set(on_name.as_bytes(), Object::Reference((on_ap_id, 0)));
                    n_dict.set(b"Off", Object::Reference((off_ap_id, 0)));
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Dictionary(n_dict));
                    widget_dict.set("AP", Object::Dictionary(ap));
                }

                new_objects.insert(
                    field.object_id.0,
                    (field.object_id.1, Object::Dictionary(widget_dict)),
                );
            }
            _ => {}
        }
    }

    if !any_field_updated {
        return Ok(raw_pdf.to_vec());
    }

    for (pid, pdict) in updated_parents {
        new_objects.insert(pid.0, (pid.1, Object::Dictionary(pdict)));
    }

    // Add newly allocated font objects
    for (id, entry) in fonts.objects.iter() {
        new_objects.insert(*id, entry.clone());
    }

    // Update AcroForm (indirect or inline in Catalog):
    // - Set /NeedAppearances false (since we emit real /AP streams)
    // - Remove stale /XFA override on hybrid XFA forms so updated AcroForm values render
    // - Merge any newly allocated fonts into /DR /Font without clobbering existing /DR entries
    if let Ok(catalog) = doc.catalog() {
        match catalog.get(b"AcroForm") {
            Ok(Object::Reference(af_id)) => {
                if let Ok(mut af_dict) = doc.get_dictionary(*af_id).cloned() {
                    update_acroform_dict(&doc, &mut af_dict, &fonts);
                    new_objects.insert(af_id.0, (af_id.1, Object::Dictionary(af_dict)));
                }
            }
            Ok(Object::Dictionary(af_inline)) => {
                if let Some(root_ref) = doc
                    .trailer
                    .get(b"Root")
                    .ok()
                    .and_then(|o| o.as_reference().ok())
                {
                    let mut af_dict = af_inline.clone();
                    update_acroform_dict(&doc, &mut af_dict, &fonts);
                    let mut new_catalog = catalog.clone();
                    new_catalog.set("AcroForm", Object::Dictionary(af_dict));
                    new_objects.insert(root_ref.0, (root_ref.1, Object::Dictionary(new_catalog)));
                }
            }
            _ => {}
        }
    }

    append_incremental_update(raw_pdf, &doc, new_objects, fonts.next_obj_num)
}

/// Appends `new_objects` to `raw_pdf` as a spec-compliant PDF incremental update,
/// automatically re-encrypting objects if the original document was owner-encrypted
/// and matching either classic xref tables or PDF 1.5+ cross-reference streams.
pub(crate) fn append_incremental_update(
    raw_pdf: &[u8],
    doc: &Document,
    mut new_objects: BTreeMap<u32, (u16, Object)>,
    mut next_obj_num: u32,
) -> Result<Vec<u8>, PdfError> {
    let pdf_header_offset = find_pdf_header_offset(raw_pdf);
    let prev_startxref = find_last_startxref(raw_pdf).ok_or(PdfError::MissingXref)?;
    let prev_is_xref_stream = is_xref_stream_at(raw_pdf, pdf_header_offset + prev_startxref);

    let root_ref = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|o| o.as_reference().ok())
        .ok_or_else(|| PdfError::FormUpdate("missing /Root in PDF trailer".into()))?;
    let info_ref = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| o.as_reference().ok());
    let id_obj = doc.trailer.get(b"ID").ok().cloned();
    let encrypt_ref = doc
        .encryption_state
        .as_ref()
        .and_then(|st| st.encrypt_object_id());

    // Encrypt newly emitted objects if original document was owner-encrypted
    if let Some(enc_state) = doc.encryption_state.as_ref() {
        for (&obj_num, (gen_num, obj)) in new_objects.iter_mut() {
            lopdf::encryption::encrypt_object(enc_state, (obj_num, *gen_num), obj)
                .map_err(|e| PdfError::FormUpdate(format!("failed to encrypt updated object: {e}")))?;
            if let Object::Stream(stream) = obj {
                stream
                    .dict
                    .set("Length", Object::Integer(stream.content.len() as i64));
            }
        }
    }

    // Assemble incremental update appended cleanly onto exact original bytes
    let mut out = raw_pdf.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }

    let mut offsets: BTreeMap<u32, (u16, usize)> = BTreeMap::new();
    for (&obj_num, (gen_num, obj)) in &new_objects {
        let rel_offset = out.len() - pdf_header_offset;
        offsets.insert(obj_num, (*gen_num, rel_offset));
        out.extend_from_slice(format!("{obj_num} {gen_num} obj\n").as_bytes());
        write_object(obj, &mut out);
        out.extend_from_slice(b"\nendobj\n");
    }

    if prev_is_xref_stream {
        // ISO 32000-1 Section 7.5.8.4: incremental update onto an XRef-stream PDF must emit an XRef stream
        let xref_obj_num = next_obj_num;
        next_obj_num += 1;
        let xref_offset = out.len() - pdf_header_offset;
        offsets.insert(xref_obj_num, (0, xref_offset));
        let new_size = next_obj_num.max(offsets.keys().copied().max().unwrap_or(0) + 1);

        let (index_arr, stream_data) = build_xref_stream_entries(&offsets);
        let mut xref_dict = Dictionary::new();
        xref_dict.set("Type", Object::Name(b"XRef".to_vec()));
        xref_dict.set("Size", Object::Integer(new_size as i64));
        xref_dict.set("Root", Object::Reference(root_ref));
        xref_dict.set("Prev", Object::Integer(prev_startxref as i64));
        xref_dict.set(
            "W",
            Object::Array(vec![
                Object::Integer(1),
                Object::Integer(4),
                Object::Integer(2),
            ]),
        );
        xref_dict.set("Index", Object::Array(index_arr));
        xref_dict.set("Length", Object::Integer(stream_data.len() as i64));
        if let Some(ir) = info_ref {
            xref_dict.set("Info", Object::Reference(ir));
        }
        if let Some(id_val) = id_obj {
            xref_dict.set("ID", id_val);
        }
        if let Some(er) = encrypt_ref {
            xref_dict.set("Encrypt", Object::Reference(er));
        }

        let xref_stream = Stream::new(xref_dict, stream_data);
        out.extend_from_slice(format!("{xref_obj_num} 0 obj\n").as_bytes());
        write_object(&Object::Stream(xref_stream), &mut out);
        out.extend_from_slice(b"\nendobj\n");
        out.extend_from_slice(format!("startxref\n{xref_offset}\n%%EOF\n").as_bytes());
    } else {
        // Classic cross-reference table + trailer
        let xref_offset = out.len() - pdf_header_offset;
        let new_size = next_obj_num.max(offsets.keys().copied().max().unwrap_or(0) + 1);

        out.extend_from_slice(b"xref\n");
        let keys: Vec<u32> = offsets.keys().copied().collect();
        let mut i = 0;
        while i < keys.len() {
            let start = keys[i];
            let mut end = i + 1;
            while end < keys.len() && keys[end] == keys[end - 1] + 1 {
                end += 1;
            }
            let count = end - i;
            out.extend_from_slice(format!("{start} {count}\n").as_bytes());
            for &k in &keys[i..end] {
                let (gen_num, off) = offsets[&k];
                out.extend_from_slice(format!("{off:010} {gen_num:05} n \n").as_bytes());
            }
            i = end;
        }

        let mut trailer = Dictionary::new();
        trailer.set("Size", Object::Integer(new_size as i64));
        trailer.set("Root", Object::Reference(root_ref));
        trailer.set("Prev", Object::Integer(prev_startxref as i64));
        if let Some(ir) = info_ref {
            trailer.set("Info", Object::Reference(ir));
        }
        if let Some(id_val) = id_obj {
            trailer.set("ID", id_val);
        }
        if let Some(er) = encrypt_ref {
            trailer.set("Encrypt", Object::Reference(er));
        }

        out.extend_from_slice(b"trailer\n");
        write_object(&Object::Dictionary(trailer), &mut out);
        out.extend_from_slice(format!("\nstartxref\n{xref_offset}\n%%EOF\n").as_bytes());
    }

    Ok(out)
}

fn update_acroform_dict(doc: &Document, af_dict: &mut Dictionary, fonts: &FontAllocator) {
    af_dict.set("NeedAppearances", Object::Boolean(false));
    // Strip stale XFA override on hybrid XFA+AcroForm PDFs so Acrobat renders the AcroForm edits
    af_dict.remove(b"XFA");

    // Preserve existing /DR entries and merge only newly allocated fonts into /DR /Font
    let mut dr_dict = resolve_dict_dict(doc, af_dict, b"DR")
        .cloned()
        .unwrap_or_default();
    let mut font_dict = resolve_dict_dict(doc, &dr_dict, b"Font")
        .cloned()
        .unwrap_or_default();

    for (&std_font, &obj_id) in &fonts.allocated_std {
        let key = std_font.resource_name().as_bytes();
        if !font_dict.has(key) {
            font_dict.set(key, Object::Reference((obj_id, 0)));
        }
    }
    if let Some(zadb_id) = fonts.zadb_id {
        if !font_dict.has(b"ZaDb") {
            font_dict.set("ZaDb", Object::Reference((zadb_id, 0)));
        }
    }
    if !font_dict.is_empty() {
        dr_dict.set("Font", Object::Dictionary(font_dict));
        af_dict.set("DR", Object::Dictionary(dr_dict));
    }
}

fn resolve_choice_selection(
    options: &[FormChoiceOption],
    selected: &str,
) -> (String, String, Option<usize>) {
    for (idx, opt) in options.iter().enumerate() {
        if opt.export_value == selected {
            return (opt.export_value.clone(), opt.label.clone(), Some(idx));
        }
    }
    for (idx, opt) in options.iter().enumerate() {
        if opt.label == selected {
            return (opt.export_value.clone(), opt.label.clone(), Some(idx));
        }
    }
    (selected.to_string(), selected.to_string(), None)
}

/// Applies optional form updates and flattens all interactive AcroForm fields directly into
/// each page's content stream (or renders Dynamic XFA forms into a standalone multi-page
/// flattened PDF), removing widget annotations and `/AcroForm` so the exported PDF is finalized
/// and non-editable across all PDF viewers.
pub fn flatten_form_pdf(
    raw_pdf: &[u8],
    updates: &[FormFieldUpdate],
) -> Result<Vec<u8>, PdfError> {
    let initial_doc = load_pdf_document(raw_pdf)?;
    let initial_pages = extract_page_metrics(&initial_doc);
    let initial_fields = extract_form_fields(&initial_doc, &initial_pages);
    if !has_visible_acroform_fields(&initial_fields) && crate::xfa::has_xfa(&initial_doc) {
        return crate::xfa::flatten_xfa_to_pdf(&initial_doc, updates);
    }

    let working_bytes = if updates.is_empty() {
        raw_pdf.to_vec()
    } else {
        apply_form_updates(raw_pdf, updates)?
    };

    let mut doc = load_pdf_document(&working_bytes)?;
    let pages = extract_page_metrics(&doc);
    let fields = extract_form_fields(&doc, &pages);

    // Grab /AcroForm /DR /Font before stripping /AcroForm so pre-existing appearance streams
    // that relied on AcroForm default fonts keep rendering cleanly when flattened.
    let acroform_dr_fonts: Option<Dictionary> = doc
        .catalog()
        .ok()
        .and_then(|cat| resolve_dict_dict(&doc, cat, b"AcroForm"))
        .and_then(|af| resolve_dict_dict(&doc, af, b"DR"))
        .and_then(|dr| resolve_dict_dict(&doc, dr, b"Font"))
        .cloned();

    // Synthesize /AP /N for any unedited visible field that has a value but no appearance stream
    // (common on PDFs created with `/NeedAppearances true`).
    ensure_missing_appearances_in_doc(&mut doc, &fields);

    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for page_id in page_ids {
        flatten_page_widgets(&mut doc, page_id, acroform_dr_fonts.as_ref());
    }

    // Remove /AcroForm from Catalog so no viewer treats the flattened PDF as an interactive form
    if let Ok(catalog) = doc.catalog_mut() {
        catalog.remove(b"AcroForm");
    }

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| PdfError::FormUpdate(format!("failed to serialize flattened PDF: {e}")))?;
    Ok(out)
}

fn ensure_missing_appearances_in_doc(doc: &mut Document, fields: &[PdfFormField]) {
    let mut std_font_ids: HashMap<StandardFont, ObjectId> = HashMap::new();
    let mut zadb_oid: Option<ObjectId> = None;

    for field in fields {
        if field.hidden || field.field_type == FormFieldType::Signature {
            continue;
        }
        let Ok(widget_dict) = doc.get_dictionary(field.object_id).cloned() else {
            continue;
        };

        let width = (field.rect[2] - field.rect[0]).abs().max(4.0);
        let height = (field.rect[3] - field.rect[1]).abs().max(4.0);
        let da = resolve_inherited_da(doc, field);
        let style = extract_widget_style(doc, &widget_dict);

        match field.field_type {
            FormFieldType::Text | FormFieldType::Dropdown => {
                if has_non_empty_single_appearance(doc, &widget_dict) {
                    continue;
                }
                let text = match &field.value {
                    FormFieldValue::Text(s) => s.clone(),
                    FormFieldValue::Choice(s) => {
                        resolve_choice_selection(&field.choice_options, s).1
                    }
                    _ => String::new(),
                };
                if text.is_empty() && style.bg_ops.is_none() && style.bc_ops.is_none() {
                    continue;
                }
                let font_oid = *std_font_ids
                    .entry(da.font_key)
                    .or_insert_with(|| add_std_font_to_doc(doc, da.font_key));
                let ap_obj = build_text_appearance_object(
                    &text,
                    width,
                    height,
                    field.multiline,
                    field.password,
                    field.comb,
                    field.max_len,
                    field.alignment,
                    &da,
                    &style,
                    font_oid.0,
                );
                let ap_oid = doc.add_object(ap_obj);
                if let Ok(w) = doc.get_dictionary_mut(field.object_id) {
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Reference(ap_oid));
                    w.set("AP", Object::Dictionary(ap));
                }
            }
            FormFieldType::Listbox => {
                if has_non_empty_single_appearance(doc, &widget_dict) {
                    continue;
                }
                let selected: Vec<String> = match &field.value {
                    FormFieldValue::Choice(s) if !s.is_empty() => vec![s.clone()],
                    FormFieldValue::MultiChoice(v) => v.clone(),
                    _ => Vec::new(),
                };
                if field.choice_options.is_empty() && selected.is_empty() {
                    continue;
                }
                let font_oid = *std_font_ids
                    .entry(da.font_key)
                    .or_insert_with(|| add_std_font_to_doc(doc, da.font_key));
                let ap_obj = build_listbox_appearance_object(
                    &field.choice_options,
                    &selected,
                    width,
                    height,
                    &da,
                    &style,
                    font_oid.0,
                );
                let ap_oid = doc.add_object(ap_obj);
                if let Ok(w) = doc.get_dictionary_mut(field.object_id) {
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Reference(ap_oid));
                    w.set("AP", Object::Dictionary(ap));
                }
            }
            FormFieldType::Checkbox => {
                let on_name = field.on_state.as_deref().unwrap_or("Yes");
                if has_non_empty_on_appearance(doc, &widget_dict, on_name) {
                    continue;
                }
                let is_checked = match &field.value {
                    FormFieldValue::Bool(b) => *b,
                    FormFieldValue::Choice(s) => s == on_name && s != "Off",
                    _ => false,
                };
                if !is_checked {
                    continue;
                }
                let zadb_id = *zadb_oid.get_or_insert_with(|| add_zadb_to_doc(doc));
                let on_oid = doc.add_object(build_checkbox_appearance_object(
                    true, width, height, &style, zadb_id.0,
                ));
                let off_oid = doc.add_object(build_checkbox_appearance_object(
                    false, width, height, &style, zadb_id.0,
                ));
                if let Ok(w) = doc.get_dictionary_mut(field.object_id) {
                    let mut n_dict = Dictionary::new();
                    n_dict.set(on_name.as_bytes(), Object::Reference(on_oid));
                    n_dict.set(b"Off", Object::Reference(off_oid));
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Dictionary(n_dict));
                    w.set("AP", Object::Dictionary(ap));
                    w.set("AS", Object::Name(on_name.as_bytes().to_vec()));
                }
            }
            FormFieldType::Radio => {
                let on_name = field.on_state.as_deref().unwrap_or("Yes");
                if has_non_empty_on_appearance(doc, &widget_dict, on_name) {
                    continue;
                }
                let is_selected = matches!(&field.value, FormFieldValue::Choice(s) if s == on_name && s != "Off");
                if !is_selected {
                    continue;
                }
                let on_oid =
                    doc.add_object(build_radio_appearance_object(true, width, height, &style));
                let off_oid =
                    doc.add_object(build_radio_appearance_object(false, width, height, &style));
                if let Ok(w) = doc.get_dictionary_mut(field.object_id) {
                    let mut n_dict = Dictionary::new();
                    n_dict.set(on_name.as_bytes(), Object::Reference(on_oid));
                    n_dict.set(b"Off", Object::Reference(off_oid));
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Dictionary(n_dict));
                    w.set("AP", Object::Dictionary(ap));
                    w.set("AS", Object::Name(on_name.as_bytes().to_vec()));
                }
            }
            FormFieldType::Button | FormFieldType::Signature => {}
        }
    }
}

fn has_non_empty_single_appearance(doc: &Document, widget_dict: &Dictionary) -> bool {
    let Some(ap_dict) = resolve_dict_dict(doc, widget_dict, b"AP") else {
        return false;
    };
    let Some(Object::Stream(stream)) = resolve_dict_entry(doc, ap_dict, b"N") else {
        return false;
    };
    if stream.content.is_empty() {
        return false;
    }
    match stream.decompressed_content() {
        Ok(bytes) => bytes.iter().any(|b| !b.is_ascii_whitespace()),
        Err(_) => stream.content.iter().any(|b| !b.is_ascii_whitespace()),
    }
}

fn add_std_font_to_doc(doc: &mut Document, font: StandardFont) -> ObjectId {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"Font".to_vec()));
    dict.set("Subtype", Object::Name(b"Type1".to_vec()));
    dict.set(
        "BaseFont",
        Object::Name(font.base_font_name().as_bytes().to_vec()),
    );
    dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    doc.add_object(Object::Dictionary(dict))
}

fn add_zadb_to_doc(doc: &mut Document) -> ObjectId {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"Font".to_vec()));
    dict.set("Subtype", Object::Name(b"Type1".to_vec()));
    dict.set("BaseFont", Object::Name(b"ZapfDingbats".to_vec()));
    doc.add_object(Object::Dictionary(dict))
}

fn flatten_page_widgets(
    doc: &mut Document,
    page_id: ObjectId,
    acroform_dr_fonts: Option<&Dictionary>,
) {
    let annots_list: Vec<Object> = {
        let Ok(page_dict) = doc.get_dictionary(page_id) else {
            return;
        };
        match resolve_dict_array(doc, page_dict, b"Annots") {
            Some(arr) => arr.to_vec(),
            None => return,
        }
    };

    let mut kept_annots: Vec<Object> = Vec::new();
    let mut flat_xobjs: Vec<(String, ObjectId, [f32; 6])> = Vec::new();

    for annot_obj in annots_list {
        let annot_dict_opt = match &annot_obj {
            Object::Reference(id) => doc.get_dictionary(*id).ok().cloned(),
            Object::Dictionary(d) => Some(d.clone()),
            _ => None,
        };
        let Some(annot_dict) = annot_dict_opt else {
            kept_annots.push(annot_obj);
            continue;
        };

        if resolve_dict_name(doc, &annot_dict, b"Subtype") != Some(b"Widget") {
            kept_annots.push(annot_obj);
            continue;
        }

        // Skip hidden/non-viewable widgets
        let annot_flags = resolve_dict_int(doc, &annot_dict, b"F").unwrap_or(0) as u32;
        if (annot_flags & (1 | 2 | 32)) != 0 {
            continue;
        }

        let Some(rect) = extract_rect(doc, &annot_dict) else {
            continue;
        };

        let Some(ap_xobj_id) =
            resolve_active_appearance_xobject(doc, &annot_dict, acroform_dr_fonts)
        else {
            continue;
        };

        let transform = compute_appearance_transform(doc, ap_xobj_id, rect);
        let name = format!("OrbFlat{}", flat_xobjs.len());
        flat_xobjs.push((name, ap_xobj_id, transform));
    }

    // Bake collected XObjects into page /Resources and /Contents
    if !flat_xobjs.is_empty() {
        // Ensure page has its own /Resources dict (handling inherited or indirect /Resources)
        let mut resources = resolve_page_resources(doc, page_id);
        let mut xobjects = resolve_dict_dict(doc, &resources, b"XObject")
            .cloned()
            .unwrap_or_default();

        let mut overlay_ops = String::from("Q\n");
        for (name, xobj_id, m) in &flat_xobjs {
            xobjects.set(name.as_bytes(), Object::Reference(*xobj_id));
            overlay_ops.push_str(&format!(
                "q\n{:.4} {:.4} {:.4} {:.4} {:.4} {:.4} cm\n/{name} Do\nQ\n",
                m[0], m[1], m[2], m[3], m[4], m[5]
            ));
        }
        resources.set("XObject", Object::Dictionary(xobjects));

        let q_stream_id = doc.add_object(Object::Stream(Stream::new(
            Dictionary::from_iter(vec![("Length", Object::Integer(2))]),
            b"q\n".to_vec(),
        )));
        let overlay_bytes = overlay_ops.into_bytes();
        let flat_stream_id = doc.add_object(Object::Stream(Stream::new(
            Dictionary::from_iter(vec![(
                "Length",
                Object::Integer(overlay_bytes.len() as i64),
            )]),
            overlay_bytes,
        )));

        let existing_contents: Vec<Object> = {
            let Ok(page_dict) = doc.get_dictionary(page_id) else {
                return;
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
        new_contents.push(Object::Reference(flat_stream_id));

        if let Ok(page_dict) = doc.get_dictionary_mut(page_id) {
            page_dict.set("Resources", Object::Dictionary(resources));
            page_dict.set("Contents", Object::Array(new_contents));
        }
    }

    // Remove widget annotations from page /Annots while preserving non-widget annotations
    if let Ok(page_dict) = doc.get_dictionary_mut(page_id) {
        if kept_annots.is_empty() {
            page_dict.remove(b"Annots");
        } else {
            page_dict.set("Annots", Object::Array(kept_annots));
        }
    }
}

pub(crate) fn resolve_page_resources(doc: &Document, mut oid: ObjectId) -> Dictionary {
    for _ in 0..16 {
        let Ok(dict) = doc.get_dictionary(oid) else {
            break;
        };
        if let Some(res) = resolve_dict_dict(doc, dict, b"Resources") {
            return res.clone();
        }
        match dict.get(b"Parent").ok() {
            Some(Object::Reference(parent)) => oid = *parent,
            _ => break,
        }
    }
    Dictionary::new()
}

fn resolve_active_appearance_xobject(
    doc: &mut Document,
    widget_dict: &Dictionary,
    acroform_dr_fonts: Option<&Dictionary>,
) -> Option<ObjectId> {
    let ap_dict = resolve_dict_dict(doc, widget_dict, b"AP")?.clone();
    let n_raw = ap_dict.get(b"N").ok()?.clone();

    let target_obj: Option<Object> = match &n_raw {
        Object::Reference(id) => match doc.get_object(*id).ok()? {
            Object::Stream(_) => Some(Object::Reference(*id)),
            Object::Dictionary(state_map) => {
                let state_key = resolve_pdf_string(doc, widget_dict, b"AS")
                    .or_else(|| resolve_pdf_string(doc, widget_dict, b"V"))
                    .unwrap_or_else(|| "Off".into());
                state_map.get(state_key.as_bytes()).ok().cloned()
            }
            _ => None,
        },
        Object::Stream(_) => Some(n_raw),
        Object::Dictionary(state_map) => {
            let state_key = resolve_pdf_string(doc, widget_dict, b"AS")
                .or_else(|| resolve_pdf_string(doc, widget_dict, b"V"))
                .unwrap_or_else(|| "Off".into());
            state_map.get(state_key.as_bytes()).ok().cloned()
        }
        _ => None,
    };

    let target_obj = target_obj?;
    let xobj_id = match target_obj {
        Object::Reference(id) => {
            if !matches!(doc.get_object(id).ok(), Some(Object::Stream(_))) {
                return None;
            }
            id
        }
        Object::Stream(stream) => doc.add_object(Object::Stream(stream)),
        _ => return None,
    };

    // Ensure the XObject has non-empty content and carries /Type /XObject /Subtype /Form
    // plus any fallback fonts from /AcroForm /DR /Font so rendering doesn't lose fonts.
    let is_non_empty = match doc.get_object(xobj_id).ok() {
        Some(Object::Stream(s)) => {
            !s.content.is_empty()
                && s.decompressed_content()
                    .map(|c| c.iter().any(|b| !b.is_ascii_whitespace()))
                    .unwrap_or(true)
        }
        _ => false,
    };
    if !is_non_empty {
        return None;
    }

    if let Some(dr_fonts) = acroform_dr_fonts {
        let existing_res = doc
            .get_object(xobj_id)
            .ok()
            .and_then(|o| o.as_stream().ok())
            .and_then(|s| resolve_dict_dict(doc, &s.dict, b"Resources"))
            .cloned()
            .unwrap_or_default();
        let mut merged_fonts = resolve_dict_dict(doc, &existing_res, b"Font")
            .cloned()
            .unwrap_or_default();
        let mut changed = false;
        for (k, v) in dr_fonts.iter() {
            if !merged_fonts.has(k) {
                merged_fonts.set(k.clone(), v.clone());
                changed = true;
            }
        }
        if changed {
            let mut next_res = existing_res;
            next_res.set("Font", Object::Dictionary(merged_fonts));
            if let Ok(Object::Stream(stream)) = doc.get_object_mut(xobj_id) {
                stream.dict.set("Type", Object::Name(b"XObject".to_vec()));
                stream.dict.set("Subtype", Object::Name(b"Form".to_vec()));
                stream.dict.set("Resources", Object::Dictionary(next_res));
            }
        }
    }

    Some(xobj_id)
}

fn compute_appearance_transform(doc: &Document, xobj_id: ObjectId, rect: [f32; 4]) -> [f32; 6] {
    let rx1 = rect[0].min(rect[2]);
    let ry1 = rect[1].min(rect[3]);
    let rx2 = rect[0].max(rect[2]);
    let ry2 = rect[1].max(rect[3]);
    let rw = (rx2 - rx1).max(0.01);
    let rh = (ry2 - ry1).max(0.01);

    let (bbox, matrix) = match doc.get_object(xobj_id).ok().and_then(|o| o.as_stream().ok()) {
        Some(stream) => {
            let bbox = resolve_dict_array(doc, &stream.dict, b"BBox")
                .and_then(|arr| {
                    if arr.len() >= 4 {
                        Some([
                            obj_to_f32(resolve_object(doc, &arr[0])?)?,
                            obj_to_f32(resolve_object(doc, &arr[1])?)?,
                            obj_to_f32(resolve_object(doc, &arr[2])?)?,
                            obj_to_f32(resolve_object(doc, &arr[3])?)?,
                        ])
                    } else {
                        None
                    }
                })
                .unwrap_or([0.0, 0.0, rw, rh]);
            let matrix = resolve_dict_array(doc, &stream.dict, b"Matrix")
                .and_then(|arr| {
                    if arr.len() >= 6 {
                        Some([
                            obj_to_f32(resolve_object(doc, &arr[0])?)?,
                            obj_to_f32(resolve_object(doc, &arr[1])?)?,
                            obj_to_f32(resolve_object(doc, &arr[2])?)?,
                            obj_to_f32(resolve_object(doc, &arr[3])?)?,
                            obj_to_f32(resolve_object(doc, &arr[4])?)?,
                            obj_to_f32(resolve_object(doc, &arr[5])?)?,
                        ])
                    } else {
                        None
                    }
                })
                .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            (bbox, matrix)
        }
        None => ([0.0, 0.0, rw, rh], [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
    };

    // Transform the 4 corners of BBox by the Form XObject's /Matrix (ISO 32000-1 §12.5.5)
    let corners = [
        (bbox[0], bbox[1]),
        (bbox[2], bbox[1]),
        (bbox[0], bbox[3]),
        (bbox[2], bbox[3]),
    ];
    let mut tx1 = f32::INFINITY;
    let mut ty1 = f32::INFINITY;
    let mut tx2 = f32::NEG_INFINITY;
    let mut ty2 = f32::NEG_INFINITY;
    for (x, y) in corners {
        let tx = matrix[0] * x + matrix[2] * y + matrix[4];
        let ty = matrix[1] * x + matrix[3] * y + matrix[5];
        tx1 = tx1.min(tx);
        ty1 = ty1.min(ty);
        tx2 = tx2.max(tx);
        ty2 = ty2.max(ty);
    }

    let tw = (tx2 - tx1).abs();
    let th = (ty2 - ty1).abs();
    if tw < 1e-4 || th < 1e-4 {
        return [1.0, 0.0, 0.0, 1.0, rx1, ry1];
    }

    let sx = rw / tw;
    let sy = rh / th;
    let e = rx1 - tx1 * sx;
    let f = ry1 - ty1 * sy;
    [sx, 0.0, 0.0, sy, e, f]
}

fn build_xref_stream_entries(offsets: &BTreeMap<u32, (u16, usize)>) -> (Vec<Object>, Vec<u8>) {
    let keys: Vec<u32> = offsets.keys().copied().collect();
    let mut index_objs = Vec::new();
    let mut stream_data = Vec::new();

    let mut i = 0;
    while i < keys.len() {
        let start = keys[i];
        let mut end = i + 1;
        while end < keys.len() && keys[end] == keys[end - 1] + 1 {
            end += 1;
        }
        let count = end - i;
        index_objs.push(Object::Integer(start as i64));
        index_objs.push(Object::Integer(count as i64));
        for &k in &keys[i..end] {
            let (gen_num, off) = offsets[&k];
            stream_data.push(1u8); // type 1 = in-use indirect object
            stream_data.extend_from_slice(&(off as u32).to_be_bytes());
            stream_data.extend_from_slice(&gen_num.to_be_bytes());
        }
        i = end;
    }

    (index_objs, stream_data)
}

fn find_pdf_header_offset(raw: &[u8]) -> usize {
    let prefix = &raw[..raw.len().min(1024)];
    prefix.windows(5).position(|w| w == b"%PDF-").unwrap_or(0)
}

fn find_last_startxref(raw: &[u8]) -> Option<usize> {
    let needle = b"startxref";
    let mut search_end = raw.len();
    while search_end >= needle.len() {
        let pos = raw[..search_end]
            .windows(needle.len())
            .rposition(|w| w == needle)?;
        let after = &raw[pos + needle.len()..];
        let mut i = 0;
        while i < after.len() && after[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < after.len() && after[i].is_ascii_digit() {
            i += 1;
        }
        if i > start {
            if let Ok(s) = std::str::from_utf8(&after[start..i]) {
                if let Ok(val) = s.parse::<usize>() {
                    return Some(val);
                }
            }
        }
        search_end = pos;
    }
    None
}

fn is_xref_stream_at(raw: &[u8], offset: usize) -> bool {
    let Some(slice) = raw.get(offset..) else {
        return false;
    };
    let trimmed = slice
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &slice[i..])
        .unwrap_or(slice);
    !trimmed.starts_with(b"xref")
}

#[allow(clippy::too_many_arguments)]
fn build_text_appearance_object(
    text: &str,
    rect_width: f32,
    rect_height: f32,
    multiline: bool,
    password: bool,
    comb: bool,
    max_len: Option<usize>,
    alignment: TextFieldAlign,
    da: &ParsedDa,
    style: &WidgetAppearanceStyle,
    font_obj_num: u32,
) -> Object {
    let (width, height) = if style.rotation == 90 || style.rotation == 270 {
        (rect_height, rect_width)
    } else {
        (rect_width, rect_height)
    };

    let display = if password {
        "*".repeat(text.chars().count())
    } else {
        text.to_string()
    };

    let font_res = da.font_key.resource_name();
    let is_mono = da.font_key.is_monospace();
    let pad_x: f32 = if comb { 0.0 } else { 3.0_f32.min(width * 0.12) };
    let avail_w = (width - pad_x * 2.0).max(4.0);

    let mut content = String::new();
    append_box_background_and_border(&mut content, width, height, style);

    content.push_str("/Tx BMC\nq\n");
    content.push_str(&format!("0 0 {width:.2} {height:.2} re W n\n"));

    if !display.is_empty() {
        content.push_str("BT\n");
        content.push_str(&format!("{}\n", da.color_ops));

        if comb {
            if let Some(cell_count) = max_len.filter(|&n| n > 0) {
                let cell_w = width / (cell_count as f32);
                let font_size = da
                    .font_size
                    .unwrap_or_else(|| (height * 0.65).clamp(6.0, 12.0))
                    .min(cell_w * 1.15)
                    .max(5.0);
                content.push_str(&format!("/{font_res} {font_size:.2} Tf\n"));
                let y = ((height - font_size) * 0.5 + font_size * 0.16).max(1.5);
                for (idx, ch) in display.chars().take(cell_count).enumerate() {
                    let s = ch.to_string();
                    let cw = estimate_text_width(&s, font_size, is_mono);
                    let x = (idx as f32) * cell_w + ((cell_w - cw) * 0.5).max(0.5);
                    content.push_str(&format!(
                        "1 0 0 1 {x:.2} {y:.2} Tm ({}) Tj\n",
                        encode_winansi_pdf_literal(&s)
                    ));
                }
            }
        } else if multiline {
            let font_size = da.font_size.unwrap_or(10.0).clamp(5.5, 18.0);
            let line_height = font_size * 1.25;
            content.push_str(&format!("/{font_res} {font_size:.2} Tf\n"));
            let lines = wrap_multiline_text(&display, avail_w, font_size, is_mono);
            let mut y = height - font_size - 2.5;
            for line in lines {
                if y < -font_size * 0.3 {
                    break;
                }
                if !line.is_empty() {
                    let lw = estimate_text_width(&line, font_size, is_mono);
                    let x = aligned_x(alignment, width, pad_x, lw);
                    content.push_str(&format!(
                        "1 0 0 1 {x:.2} {y:.2} Tm ({}) Tj\n",
                        encode_winansi_pdf_literal(&line)
                    ));
                }
                y -= line_height;
            }
        } else {
            let single_line = display.replace(['\r', '\n'], " ");
            let base_fs = da
                .font_size
                .unwrap_or_else(|| (height * 0.65).clamp(6.0, 12.0));
            let mut font_size = base_fs.clamp(5.0, (height * 0.88).max(6.0));
            if da.font_size.is_none() {
                let tw = estimate_text_width(&single_line, font_size, is_mono);
                if tw > avail_w && tw > 0.0 {
                    font_size = (font_size * (avail_w / tw)).clamp(5.5, font_size);
                }
            }
            content.push_str(&format!("/{font_res} {font_size:.2} Tf\n"));
            let tw = estimate_text_width(&single_line, font_size, is_mono);
            let x = aligned_x(alignment, width, pad_x, tw);
            let y = ((height - font_size) * 0.5 + font_size * 0.16).max(1.5);
            content.push_str(&format!(
                "1 0 0 1 {x:.2} {y:.2} Tm ({}) Tj\n",
                encode_winansi_pdf_literal(&single_line)
            ));
        }

        content.push_str("ET\n");
    }

    content.push_str("Q\nEMC\n");

    let mut font_res_dict = Dictionary::new();
    font_res_dict.set(font_res.as_bytes(), Object::Reference((font_obj_num, 0)));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(font_res_dict));

    build_form_xobject_stream(content.into_bytes(), width, height, style.rotation, Some(resources))
}

fn build_listbox_appearance_object(
    options: &[FormChoiceOption],
    selected_exports: &[String],
    rect_width: f32,
    rect_height: f32,
    da: &ParsedDa,
    style: &WidgetAppearanceStyle,
    font_obj_num: u32,
) -> Object {
    let (width, height) = if style.rotation == 90 || style.rotation == 270 {
        (rect_height, rect_width)
    } else {
        (rect_width, rect_height)
    };
    let font_res = da.font_key.resource_name();
    let font_size = da.font_size.unwrap_or(9.5).clamp(6.0, 12.0);
    let row_h = (font_size * 1.35).max(10.0);

    let mut content = String::new();
    append_box_background_and_border(&mut content, width, height, style);
    content.push_str("q\n");
    content.push_str(&format!("0 0 {width:.2} {height:.2} re W n\n"));

    let mut y_top = height - 1.5;
    for opt in options {
        if y_top - row_h < -2.0 {
            break;
        }
        let is_selected = selected_exports
            .iter()
            .any(|s| s == &opt.export_value || s == &opt.label);
        if is_selected {
            content.push_str("0.84 0.89 0.96 rg\n");
            content.push_str(&format!(
                "1.0 {:.2} {:.2} {:.2} re f\n",
                y_top - row_h,
                (width - 2.0).max(1.0),
                row_h
            ));
        }
        content.push_str("BT\n");
        content.push_str(&format!("/{font_res} {font_size:.2} Tf\n"));
        content.push_str(&format!("{}\n", da.color_ops));
        let baseline = y_top - row_h + (row_h - font_size) * 0.5 + font_size * 0.15;
        content.push_str(&format!(
            "1 0 0 1 3.50 {baseline:.2} Tm ({}) Tj\n",
            encode_winansi_pdf_literal(&opt.label)
        ));
        content.push_str("ET\n");
        y_top -= row_h;
    }

    content.push_str("Q\n");

    let mut font_res_dict = Dictionary::new();
    font_res_dict.set(font_res.as_bytes(), Object::Reference((font_obj_num, 0)));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(font_res_dict));

    build_form_xobject_stream(content.into_bytes(), width, height, style.rotation, Some(resources))
}

fn build_checkbox_appearance_object(
    checked: bool,
    width: f32,
    height: f32,
    style: &WidgetAppearanceStyle,
    zadb_obj_num: u32,
) -> Object {
    let mut content = String::new();
    content.push_str("q\n");
    append_box_background_and_border(&mut content, width, height, style);
    if checked {
        let glyph = style
            .caption
            .as_deref()
            .filter(|c| !c.is_empty())
            .unwrap_or("4"); // ZapfDingbats '4' = checkmark
        let fs = (width.min(height) * 0.78).clamp(6.0, 18.0);
        let x = ((width - fs * 0.72) * 0.5).max(1.0);
        let y = ((height - fs * 0.78) * 0.5).max(1.0);
        content.push_str("BT\n");
        content.push_str(&format!("/ZaDb {fs:.2} Tf\n"));
        content.push_str("0.08 0.10 0.14 rg\n");
        content.push_str(&format!(
            "1 0 0 1 {x:.2} {y:.2} Tm ({}) Tj\n",
            encode_winansi_pdf_literal(glyph)
        ));
        content.push_str("ET\n");
    }
    content.push_str("Q\n");

    let mut font_res_dict = Dictionary::new();
    font_res_dict.set("ZaDb", Object::Reference((zadb_obj_num, 0)));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(font_res_dict));

    build_form_xobject_stream(content.into_bytes(), width, height, 0, Some(resources))
}

fn build_radio_appearance_object(
    selected: bool,
    width: f32,
    height: f32,
    style: &WidgetAppearanceStyle,
) -> Object {
    let cx = width / 2.0;
    let cy = height / 2.0;
    let r = (width.min(height) / 2.0 - 1.0).max(1.8);
    let k = r * 0.5522847;
    let mut content = String::new();
    content.push_str("q\n");
    if let Some(ref bg) = style.bg_ops {
        content.push_str(&format!("{bg}\n"));
        content.push_str(&circle_path(cx, cy, r, k));
        content.push_str("f\n");
    }
    if let Some(ref bc) = style.bc_ops {
        if style.border_width > 0.0 {
            content.push_str(&format!("{bc} {:.2} w\n", style.border_width));
            content.push_str(&circle_path(cx, cy, r, k));
            content.push_str("S\n");
        }
    }
    if selected {
        let ir = (r * 0.55).max(1.2);
        let ik = ir * 0.5522847;
        content.push_str("0.08 0.10 0.14 rg\n");
        content.push_str(&circle_path(cx, cy, ir, ik));
        content.push_str("f\n");
    }
    content.push_str("Q\n");

    build_form_xobject_stream(content.into_bytes(), width, height, 0, None)
}

fn append_box_background_and_border(
    content: &mut String,
    width: f32,
    height: f32,
    style: &WidgetAppearanceStyle,
) {
    if let Some(ref bg) = style.bg_ops {
        content.push_str(&format!("q\n{bg}\n0 0 {width:.2} {height:.2} re f\nQ\n"));
    }
    if let Some(ref bc) = style.bc_ops {
        if style.border_width > 0.0 {
            let bw = style.border_width;
            let half = bw * 0.5;
            content.push_str(&format!(
                "q\n{bc} {bw:.2} w\n{half:.2} {half:.2} {:.2} {:.2} re S\nQ\n",
                (width - bw).max(0.5),
                (height - bw).max(0.5)
            ));
        }
    }
}

fn build_form_xobject_stream(
    content: Vec<u8>,
    width: f32,
    height: f32,
    rotation: i32,
    resources: Option<Dictionary>,
) -> Object {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Form".to_vec()));
    dict.set("FormType", Object::Integer(1));
    dict.set(
        "BBox",
        Object::Array(vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(width),
            Object::Real(height),
        ]),
    );
    match rotation.rem_euclid(360) {
        90 => {
            dict.set(
                "Matrix",
                Object::Array(vec![
                    Object::Integer(0),
                    Object::Integer(1),
                    Object::Integer(-1),
                    Object::Integer(0),
                    Object::Real(height),
                    Object::Integer(0),
                ]),
            );
        }
        180 => {
            dict.set(
                "Matrix",
                Object::Array(vec![
                    Object::Integer(-1),
                    Object::Integer(0),
                    Object::Integer(0),
                    Object::Integer(-1),
                    Object::Real(width),
                    Object::Real(height),
                ]),
            );
        }
        270 => {
            dict.set(
                "Matrix",
                Object::Array(vec![
                    Object::Integer(0),
                    Object::Integer(-1),
                    Object::Integer(1),
                    Object::Integer(0),
                    Object::Integer(0),
                    Object::Real(width),
                ]),
            );
        }
        _ => {}
    }
    if let Some(res) = resources {
        dict.set("Resources", Object::Dictionary(res));
    }
    dict.set("Length", Object::Integer(content.len() as i64));
    Object::Stream(Stream::new(dict, content))
}

fn aligned_x(alignment: TextFieldAlign, width: f32, pad_x: f32, text_width: f32) -> f32 {
    match alignment {
        TextFieldAlign::Left => pad_x,
        TextFieldAlign::Center => ((width - text_width) * 0.5).max(pad_x),
        TextFieldAlign::Right => (width - pad_x - text_width).max(pad_x),
    }
}

pub(crate) fn wrap_multiline_text(
    text: &str,
    max_width: f32,
    font_size: f32,
    is_mono: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    for para in normalized.split('\n') {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in para.split(' ') {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if estimate_text_width(&candidate, font_size, is_mono) <= max_width {
                current = candidate;
            } else {
                if !current.is_empty() {
                    lines.push(current);
                    current = String::new();
                }
                if estimate_text_width(word, font_size, is_mono) <= max_width {
                    current = word.to_string();
                } else {
                    // Break overlong token by character
                    for ch in word.chars() {
                        let mut next = current.clone();
                        next.push(ch);
                        if !current.is_empty()
                            && estimate_text_width(&next, font_size, is_mono) > max_width
                        {
                            lines.push(current);
                            current = ch.to_string();
                        } else {
                            current = next;
                        }
                    }
                }
            }
        }
        lines.push(current);
    }
    lines
}

pub(crate) fn estimate_text_width(text: &str, font_size: f32, is_mono: bool) -> f32 {
    if is_mono {
        return (text.chars().count() as f32) * font_size * 0.60;
    }
    let mut total = 0.0_f32;
    for ch in text.chars() {
        let factor = match ch {
            ' ' | 'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | '\'' | '|' => 0.28,
            'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' | '/' => 0.34,
            'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.84,
            'A'..='Z' => 0.68,
            '0'..='9' => 0.56,
            _ => 0.54,
        };
        total += factor * font_size;
    }
    total
}

pub(crate) fn circle_path(cx: f32, cy: f32, r: f32, k: f32) -> String {
    format!(
        "{:.2} {:.2} m\n\
         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n\
         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n\
         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n\
         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        cx + r,
        cy,
        cx + r,
        cy + k,
        cx + k,
        cy + r,
        cx,
        cy + r,
        cx - k,
        cy + r,
        cx - r,
        cy + k,
        cx - r,
        cy,
        cx - r,
        cy - k,
        cx - k,
        cy - r,
        cx,
        cy - r,
        cx + k,
        cy - r,
        cx + r,
        cy - k,
        cx + r,
        cy,
    )
}

/// Encodes text into a PDF literal string for Type1 WinAnsiEncoding fonts,
/// preserving Windows-1252 / Latin-1 accented & punctuation characters via octal escapes.
pub(crate) fn encode_winansi_pdf_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c => {
                if let Some(byte) = unicode_to_winansi(c) {
                    out.push_str(&format!("\\{byte:03o}"));
                } else {
                    out.push('?');
                }
            }
        }
    }
    out
}

fn unicode_to_winansi(ch: char) -> Option<u8> {
    let cp = ch as u32;
    if (0xA0..=0xFF).contains(&cp) {
        return Some(cp as u8);
    }
    match ch {
        '\u{20AC}' => Some(0x80), // €
        '\u{201A}' => Some(0x82), // ‚
        '\u{0192}' => Some(0x83), // ƒ
        '\u{201E}' => Some(0x84), // „
        '\u{2026}' => Some(0x85), // …
        '\u{2020}' => Some(0x86), // †
        '\u{2021}' => Some(0x87), // ‡
        '\u{02C6}' => Some(0x88), // ˆ
        '\u{2030}' => Some(0x89), // ‰
        '\u{0160}' => Some(0x8A), // Š
        '\u{2039}' => Some(0x8B), // ‹
        '\u{0152}' => Some(0x8C), // Œ
        '\u{017D}' => Some(0x8E), // Ž
        '\u{2018}' => Some(0x91), // ‘
        '\u{2019}' => Some(0x92), // ’
        '\u{201C}' => Some(0x93), // “
        '\u{201D}' => Some(0x94), // ”
        '\u{2022}' => Some(0x95), // •
        '\u{2013}' => Some(0x96), // –
        '\u{2014}' => Some(0x97), // —
        '\u{02DC}' => Some(0x98), // ˜
        '\u{2122}' => Some(0x99), // ™
        '\u{0161}' => Some(0x9A), // š
        '\u{203A}' => Some(0x9B), // ›
        '\u{0153}' => Some(0x9C), // œ
        '\u{017E}' => Some(0x9E), // ž
        '\u{0178}' => Some(0x9F), // Ÿ
        _ => None,
    }
}

fn write_object(obj: &Object, out: &mut Vec<u8>) {
    match obj {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Boolean(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(r) => out.extend_from_slice(format!("{r:.4}").as_bytes()),
        Object::Name(n) => {
            out.push(b'/');
            for &b in n {
                if b <= 32
                    || b >= 127
                    || matches!(
                        b,
                        b'#' | b'/' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'%'
                    )
                {
                    out.extend_from_slice(format!("#{b:02X}").as_bytes());
                } else {
                    out.push(b);
                }
            }
        }
        Object::String(bytes, lopdf::StringFormat::Hexadecimal) => {
            out.push(b'<');
            for &b in bytes {
                out.extend_from_slice(format!("{b:02X}").as_bytes());
            }
            out.push(b'>');
        }
        Object::String(bytes, lopdf::StringFormat::Literal) => {
            out.push(b'(');
            for &b in bytes {
                match b {
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    b'(' => out.extend_from_slice(b"\\("),
                    b')' => out.extend_from_slice(b"\\)"),
                    b'\n' => out.extend_from_slice(b"\\n"),
                    b'\r' => out.extend_from_slice(b"\\r"),
                    _ => out.push(b),
                }
            }
            out.push(b')');
        }
        Object::Array(arr) => {
            out.push(b'[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                write_object(item, out);
            }
            out.push(b']');
        }
        Object::Dictionary(dict) => {
            out.extend_from_slice(b"<< ");
            for (k, v) in dict.iter() {
                write_object(&Object::Name(k.clone()), out);
                out.push(b' ');
                write_object(v, out);
                out.push(b' ');
            }
            out.extend_from_slice(b">>");
        }
        Object::Reference((id, gen_num)) => {
            out.extend_from_slice(format!("{id} {gen_num} R").as_bytes());
        }
        Object::Stream(stream) => {
            let mut dict = stream.dict.clone();
            dict.set("Length", Object::Integer(stream.content.len() as i64));
            write_object(&Object::Dictionary(dict), out);
            out.extend_from_slice(b"\nstream\n");
            out.extend_from_slice(&stream.content);
            out.extend_from_slice(b"\nendstream");
        }
    }
}
