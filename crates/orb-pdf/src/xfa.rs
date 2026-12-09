use std::collections::{BTreeMap, HashMap};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde::{Deserialize, Serialize};

use crate::forms::{
    FormChoiceOption, FormFieldType, FormFieldUpdate, FormFieldValue, TextFieldAlign,
    append_incremental_update, encode_winansi_pdf_literal, estimate_text_width,
    next_available_obj_num, resolve_dict_array, resolve_dict_dict, wrap_multiline_text,
};
use crate::{PdfError, resolve_object};

const MAX_REPEATING_INSTANCES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum XfaFormKind {
    Dynamic,
    Hybrid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XfaFormDocument {
    pub kind: XfaFormKind,
    pub title: Option<String>,
    pub xfa_version: Option<String>,
    pub has_datasets: bool,
    pub sections: Vec<XfaSection>,
    pub fields: Vec<XfaField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XfaSection {
    pub id: String,
    pub title: String,
    pub items: Vec<XfaItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum XfaItem {
    Heading { text: String, level: u8 },
    Text { text: String },
    FieldRef { field_id: String },
    Divider,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XfaField {
    pub id: String,
    /// Unique SOM-like field path used in `FormFieldUpdate.field_name`.
    pub name: String,
    /// Ordered XML element path under `<xfa:data>`, supporting `[idx]` indices for repeating nodes.
    pub data_path: Vec<String>,
    pub label: String,
    pub tooltip: Option<String>,
    pub section_id: String,
    pub section_title: String,
    pub field_type: FormFieldType,
    pub value: FormFieldValue,
    pub read_only: bool,
    pub required: bool,
    pub multiline: bool,
    pub password: bool,
    pub comb: bool,
    pub max_len: Option<u32>,
    pub editable: bool,
    pub multi_select: bool,
    pub alignment: TextFieldAlign,
    pub input_hint: Option<String>,
    pub on_value: Option<String>,
    pub off_value: Option<String>,
    pub choice_options: Vec<FormChoiceOption>,
}

/// Returns true if the PDF contains an `/AcroForm /XFA` entry.
pub fn has_xfa(doc: &Document) -> bool {
    let Ok(catalog) = doc.catalog() else {
        return false;
    };
    let Some(af_dict) = resolve_dict_dict(doc, catalog, b"AcroForm") else {
        return false;
    };
    af_dict.has(b"XFA")
}

#[derive(Debug)]
enum XfaStorage {
    /// `/XFA` is an array `[name1, stream1, name2, stream2, ...]`
    PacketArray {
        template_xml: Option<String>,
        datasets_xml: Option<String>,
        datasets_obj_id: Option<ObjectId>,
        form_xml: Option<String>,
    },
    /// `/XFA` is a single `<xdp:xdp>` stream
    SingleStream {
        xdp_xml: String,
        stream_obj_id: Option<ObjectId>,
    },
}

fn read_xfa_storage(doc: &Document) -> Option<XfaStorage> {
    let catalog = doc.catalog().ok()?;
    let af_dict = resolve_dict_dict(doc, catalog, b"AcroForm")?;
    let raw_xfa = af_dict.get(b"XFA").ok()?;

    // Handle direct or indirect single stream
    if let Object::Reference(oid) = raw_xfa {
        if let Ok(Object::Stream(stream)) = doc.get_object(*oid) {
            let xml = decode_stream_utf8(stream)?;
            return Some(XfaStorage::SingleStream {
                xdp_xml: xml,
                stream_obj_id: Some(*oid),
            });
        }
    } else if let Object::Stream(stream) = raw_xfa {
        let xml = decode_stream_utf8(stream)?;
        return Some(XfaStorage::SingleStream {
            xdp_xml: xml,
            stream_obj_id: None,
        });
    }

    // Handle array of alternating [name, streamRef, ...]
    let arr = resolve_dict_array(doc, af_dict, b"XFA")?;
    let mut template_parts: Vec<String> = Vec::new();
    let mut datasets_parts: Vec<String> = Vec::new();
    let mut form_parts: Vec<String> = Vec::new();
    let mut datasets_obj_id: Option<ObjectId> = None;

    let mut i = 0;
    while i + 1 < arr.len() {
        let key = match resolve_object(doc, &arr[i]) {
            Some(Object::String(bytes, _)) => String::from_utf8_lossy(bytes).into_owned(),
            Some(Object::Name(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            _ => {
                i += 2;
                continue;
            }
        };
        let stream_obj = &arr[i + 1];
        let obj_id = match stream_obj {
            Object::Reference(id) => Some(*id),
            _ => None,
        };
        let xml_opt = match resolve_object(doc, stream_obj) {
            Some(Object::Stream(s)) => decode_stream_utf8(s),
            _ => None,
        };

        if let Some(xml) = xml_opt {
            match key.as_str() {
                "template" => template_parts.push(xml),
                "datasets" => {
                    if datasets_obj_id.is_none() {
                        datasets_obj_id = obj_id;
                    }
                    datasets_parts.push(xml);
                }
                "form" => form_parts.push(xml),
                _ => {}
            }
        }
        i += 2;
    }

    let template_xml = if template_parts.is_empty() {
        None
    } else {
        Some(template_parts.concat())
    };
    let datasets_xml = if datasets_parts.is_empty() {
        None
    } else {
        Some(datasets_parts.concat())
    };
    let form_xml = if form_parts.is_empty() {
        None
    } else {
        Some(form_parts.concat())
    };

    Some(XfaStorage::PacketArray {
        template_xml,
        datasets_xml,
        datasets_obj_id,
        form_xml,
    })
}

fn decode_stream_utf8(stream: &Stream) -> Option<String> {
    let bytes = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    if bytes.is_empty() {
        return None;
    }
    let text = if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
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
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Some(text.trim_start_matches('\u{feff}').to_string())
}

// ---------------------------------------------------------------------------
// Minimal Lossless XML DOM built on quick-xml 0.42
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct XmlElement {
    qname: String,
    local: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
}

#[derive(Debug, Clone)]
enum XmlNode {
    Element(XmlElement),
    Text(String),
}

impl XmlElement {
    fn new_element(qname: impl Into<String>) -> Self {
        let q = qname.into();
        let local = local_name_str(&q).to_string();
        Self {
            qname: q,
            local,
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    fn attr(&self, target_local: &str) -> Option<&str> {
        for (k, v) in &self.attrs {
            if local_name_str(k) == target_local {
                return Some(v.as_str());
            }
        }
        None
    }

    fn child_elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|n| match n {
            XmlNode::Element(el) => Some(el),
            XmlNode::Text(_) => None,
        })
    }

    fn child_elements_mut(&mut self) -> impl Iterator<Item = &mut XmlElement> {
        self.children.iter_mut().filter_map(|n| match n {
            XmlNode::Element(el) => Some(el),
            XmlNode::Text(_) => None,
        })
    }

    fn first_child(&self, local: &str) -> Option<&XmlElement> {
        self.child_elements().find(|c| c.local == local)
    }

    fn first_child_mut(&mut self, local: &str) -> Option<&mut XmlElement> {
        self.child_elements_mut().find(|c| c.local == local)
    }

    fn children_named<'a>(&'a self, local: &'a str) -> impl Iterator<Item = &'a XmlElement> {
        self.child_elements().filter(move |c| c.local == local)
    }

    fn text_content(&self) -> String {
        let mut out = String::new();
        collect_text_recursive(self, &mut out, false);
        out
    }

    fn rich_text_content(&self) -> String {
        let mut out = String::new();
        collect_text_recursive(self, &mut out, true);
        collapse_rich_whitespace(&out)
    }

    fn set_text(&mut self, text: &str) {
        self.children.clear();
        if !text.is_empty() {
            self.children.push(XmlNode::Text(text.to_string()));
        }
    }
}

fn collect_text_recursive(el: &XmlElement, out: &mut String, insert_block_breaks: bool) {
    for child in &el.children {
        match child {
            XmlNode::Text(t) => out.push_str(t),
            XmlNode::Element(sub) => {
                if insert_block_breaks
                    && matches!(sub.local.as_str(), "br" | "p" | "div" | "li")
                    && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
                collect_text_recursive(sub, out, insert_block_breaks);
                if insert_block_breaks
                    && matches!(sub.local.as_str(), "p" | "div" | "li")
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
        }
    }
}

fn collapse_rich_whitespace(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        let collapsed: Vec<&str> = line.split_whitespace().collect();
        if !collapsed.is_empty() {
            lines.push(collapsed.join(" "));
        }
    }
    lines.join("\n")
}

fn local_name_str(qname: &str) -> &str {
    match qname.rsplit_once(':') {
        Some((_, local)) => local,
        None => qname,
    }
}

fn resolve_general_ref(r: &BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = r.resolve_char_ref() {
        return ch.to_string();
    }
    match r.as_ref() {
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "amp" => "&".to_string(),
        "apos" => "'".to_string(),
        "quot" => "\"".to_string(),
        other => format!("&{other};"),
    }
}

fn extract_attrs(e: &BytesStart<'_>) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_string();
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or(attr.value)
            .into_owned();
        attrs.push((key, val));
    }
    attrs
}

fn parse_xml_root(xml: &str) -> Option<XmlElement> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut stack: Vec<XmlElement> = Vec::new();
    let mut root: Option<XmlElement> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let qname = e.name().as_ref().to_string();
                let local = local_name_str(&qname).to_string();
                let attrs = extract_attrs(&e);
                stack.push(XmlElement {
                    qname,
                    local,
                    attrs,
                    children: Vec::new(),
                });
            }
            Ok(Event::Empty(e)) => {
                let qname = e.name().as_ref().to_string();
                let local = local_name_str(&qname).to_string();
                let attrs = extract_attrs(&e);
                let el = XmlElement {
                    qname,
                    local,
                    attrs,
                    children: Vec::new(),
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlNode::Element(el));
                } else if root.is_none() {
                    root = Some(el);
                }
            }
            Ok(Event::Text(t)) => {
                if let Some(parent) = stack.last_mut() {
                    let s = t.xml10_content();
                    if !s.is_empty() {
                        push_text_node(parent, &s);
                    }
                }
            }
            Ok(Event::CData(c)) => {
                if let Some(parent) = stack.last_mut() {
                    let s = c.xml10_content();
                    if !s.is_empty() {
                        push_text_node(parent, &s);
                    }
                }
            }
            Ok(Event::GeneralRef(r)) => {
                if let Some(parent) = stack.last_mut() {
                    let s = resolve_general_ref(&r);
                    push_text_node(parent, &s);
                }
            }
            Ok(Event::End(_)) => {
                if let Some(el) = stack.pop() {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlNode::Element(el));
                    } else {
                        root = Some(el);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    // Recover if an XML packet was slightly truncated without closing outer tags
    while let Some(el) = stack.pop() {
        if let Some(parent) = stack.last_mut() {
            parent.children.push(XmlNode::Element(el));
        } else if root.is_none() {
            root = Some(el);
        }
    }

    root
}

fn push_text_node(parent: &mut XmlElement, s: &str) {
    if let Some(XmlNode::Text(existing)) = parent.children.last_mut() {
        existing.push_str(s);
    } else {
        parent.children.push(XmlNode::Text(s.to_string()));
    }
}

fn serialize_xml_element(el: &XmlElement, out: &mut String) {
    out.push('<');
    out.push_str(&el.qname);
    for (k, v) in &el.attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        write_xml_escaped_attr(v, out);
        out.push('"');
    }
    if el.children.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for child in &el.children {
        match child {
            XmlNode::Text(t) => write_xml_escaped_text(t, out),
            XmlNode::Element(sub) => serialize_xml_element(sub, out),
        }
    }
    out.push_str("</");
    out.push_str(&el.qname);
    out.push('>');
}

fn write_xml_escaped_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
}

fn write_xml_escaped_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
}

// ---------------------------------------------------------------------------
// XFA Parsing (Template + Datasets)
// ---------------------------------------------------------------------------

/// Parses any embedded XFA form definition (`<template>` + `<xfa:datasets>`) from the PDF.
pub fn extract_xfa_form(doc: &Document, has_acroform_fields: bool) -> Option<XfaFormDocument> {
    let storage = read_xfa_storage(doc)?;
    let (template_el, datasets_el, has_datasets) = match storage {
        XfaStorage::PacketArray {
            template_xml,
            datasets_xml,
            form_xml,
            ..
        } => {
            let tmpl = template_xml.as_deref().and_then(parse_xml_root)?;
            let ds = datasets_xml.as_deref().and_then(parse_xml_root);
            let fallback_ds = if ds.is_none() {
                form_xml.as_deref().and_then(parse_xml_root)
            } else {
                None
            };
            let has_ds = ds.is_some();
            (tmpl, ds.or(fallback_ds), has_ds)
        }
        XfaStorage::SingleStream { xdp_xml, .. } => {
            let xdp = parse_xml_root(&xdp_xml)?;
            let tmpl = if xdp.local == "template" {
                xdp.clone()
            } else {
                find_descendant_by_local(&xdp, "template")?.clone()
            };
            let ds = find_descendant_by_local(&xdp, "datasets").cloned();
            let has_ds = ds.is_some();
            (tmpl, ds, has_ds)
        }
    };

    let data_root = datasets_el.as_ref().and_then(find_data_root);
    let xfa_version = extract_xfa_version(&template_el);

    let mut parser = TemplateParser {
        data_root,
        sections: Vec::new(),
        fields: Vec::new(),
        used_field_names: HashMap::new(),
        title: None,
        section_counter: 0,
        field_counter: 0,
    };

    parser.parse_template(&template_el);

    // Filter out completely empty sections
    let sections: Vec<XfaSection> = parser
        .sections
        .into_iter()
        .filter(|s| !s.items.is_empty())
        .collect();

    if parser.fields.is_empty() && sections.is_empty() {
        return None;
    }

    Some(XfaFormDocument {
        kind: if has_acroform_fields {
            XfaFormKind::Hybrid
        } else {
            XfaFormKind::Dynamic
        },
        title: parser.title,
        xfa_version,
        has_datasets,
        sections,
        fields: parser.fields,
    })
}

fn find_descendant_by_local<'a>(el: &'a XmlElement, target: &str) -> Option<&'a XmlElement> {
    if el.local == target {
        return Some(el);
    }
    for child in el.child_elements() {
        if let Some(found) = find_descendant_by_local(child, target) {
            return Some(found);
        }
    }
    None
}

fn find_data_root(datasets_el: &XmlElement) -> Option<&XmlElement> {
    if datasets_el.local == "data" {
        return Some(datasets_el);
    }
    datasets_el.first_child("data")
}

fn find_data_root_mut(datasets_el: &mut XmlElement) -> Option<&mut XmlElement> {
    if datasets_el.local == "data" {
        return Some(datasets_el);
    }
    datasets_el.first_child_mut("data")
}

fn extract_xfa_version(template_el: &XmlElement) -> Option<String> {
    for (k, v) in &template_el.attrs {
        if k == "xmlns" || k.starts_with("xmlns:") {
            if let Some(rest) = v.strip_prefix("http://www.xfa.org/schema/xfa-template/") {
                let ver = rest.trim_end_matches('/');
                if !ver.is_empty() {
                    return Some(ver.to_string());
                }
            }
        }
    }
    None
}

struct TemplateParser<'a> {
    data_root: Option<&'a XmlElement>,
    sections: Vec<XfaSection>,
    fields: Vec<XfaField>,
    used_field_names: HashMap<String, usize>,
    title: Option<String>,
    section_counter: usize,
    field_counter: usize,
}

impl<'a> TemplateParser<'a> {
    fn parse_template(&mut self, template_el: &XmlElement) {
        // Extract optional form title from <template><subform><desc><text name="title">
        let top_subforms: Vec<&XmlElement> = template_el.children_named("subform").collect();
        for sf in &top_subforms {
            if self.title.is_none() {
                self.title = extract_subform_desc_title(sf);
            }
        }

        let mut path = Vec::new();
        for sf in top_subforms {
            self.walk_subform(sf, &mut path, 0, None);
        }

        // If title wasn't in <desc>, promote the very first level-1 heading if present
        if self.title.is_none() {
            for sec in &self.sections {
                for item in &sec.items {
                    if let XfaItem::Heading { text, level: 1 } = item {
                        self.title = Some(text.clone());
                        break;
                    }
                }
                if self.title.is_some() {
                    break;
                }
            }
        }
    }

    fn ensure_section(&mut self, current_idx: Option<usize>) -> usize {
        if let Some(idx) = current_idx {
            return idx;
        }
        let title = self
            .title
            .clone()
            .unwrap_or_else(|| "Form Fields".to_string());
        self.create_section(&title)
    }

    fn create_section(&mut self, title: &str) -> usize {
        self.section_counter += 1;
        let id = format!("xfa-sec-{}", self.section_counter);
        self.sections.push(XfaSection {
            id,
            title: title.to_string(),
            items: Vec::new(),
        });
        self.sections.len() - 1
    }

    fn walk_subform(
        &mut self,
        sf: &XmlElement,
        path: &mut Vec<String>,
        depth: usize,
        parent_section: Option<usize>,
    ) {
        if is_hidden_presence(sf) {
            return;
        }

        let bind_info = parse_bind_info(sf);
        let raw_name = sf.attr("name").unwrap_or("").trim();
        let has_name = !raw_name.is_empty() && !raw_name.starts_with('#');

        // Determine repeating occurrence count from <occur> + existing dataset instances
        let (min_occur, max_occur, initial_occur) = parse_occur(sf);
        let is_repeatable = max_occur.is_none() || max_occur.unwrap_or(1) > 1;

        let instance_count = if is_repeatable && has_name && bind_info.match_kind != BindMatch::None
        {
            let existing = self.count_dataset_children(path, raw_name);
            let desired = existing.max(initial_occur).max(min_occur).max(1);
            let capped = match max_occur {
                Some(max_v) => desired.min(max_v),
                None => desired,
            };
            capped.clamp(1, MAX_REPEATING_INSTANCES)
        } else {
            1
        };

        for inst_idx in 0..instance_count {
            let pushed = match &bind_info.match_kind {
                BindMatch::None => false,
                BindMatch::DataRef(ref_path) => {
                    for seg in ref_path {
                        path.push(seg.clone());
                    }
                    true
                }
                BindMatch::Normal => {
                    if has_name {
                        let seg = if instance_count > 1 {
                            format!("{raw_name}[{inst_idx}]")
                        } else {
                            raw_name.to_string()
                        };
                        path.push(seg);
                        true
                    } else {
                        false
                    }
                }
            };

            let pushed_len = match &bind_info.match_kind {
                BindMatch::DataRef(ref_path) => ref_path.len(),
                _ => usize::from(pushed),
            };

            // Decide whether this subform opens a new visual section
            let mut active_section = parent_section;
            let promotes_section = depth == 1
                && has_meaningful_subform_content(sf)
                && (has_human_section_name(raw_name) || extract_leading_heading(sf).is_some());

            if promotes_section {
                let base_title = extract_leading_heading(sf)
                    .or_else(|| {
                        if has_human_section_name(raw_name) {
                            Some(humanize_identifier(raw_name))
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| format!("Section {}", self.section_counter + 1));
                let title = if instance_count > 1 {
                    format!("{base_title} #{}", inst_idx + 1)
                } else {
                    base_title
                };
                active_section = Some(self.create_section(&title));
            } else if instance_count > 1 && has_meaningful_subform_content(sf) {
                let base_title = if has_human_section_name(raw_name) {
                    humanize_identifier(raw_name)
                } else {
                    "Entry".to_string()
                };
                let sec_idx = self.ensure_section(active_section);
                active_section = Some(sec_idx);
                self.sections[sec_idx].items.push(XfaItem::Heading {
                    text: format!("{base_title} #{}", inst_idx + 1),
                    level: 3,
                });
            }

            // Track duplicate sibling field/exclGroup names under the same subform
            let mut sibling_counts: HashMap<String, usize> = HashMap::new();
            for child in sf.child_elements() {
                if matches!(child.local.as_str(), "field" | "exclGroup") {
                    if let Some(n) = child.attr("name").filter(|s| !s.trim().is_empty()) {
                        *sibling_counts.entry(n.trim().to_string()).or_insert(0) += 1;
                    }
                }
            }
            let mut sibling_seen: HashMap<String, usize> = HashMap::new();

            for child in sf.child_elements() {
                match child.local.as_str() {
                    "pageSet" | "proto" | "variables" | "script" | "event" | "calculate"
                    | "validate" | "bind" | "occur" | "desc" | "keep" | "break" | "breakBefore"
                    | "breakAfter" | "overflow" | "margin" | "border" | "para" | "font"
                    | "bookend" | "extras" | "assist" => continue,
                    "subform" | "area" | "subformSet" => {
                        self.walk_subform(child, path, depth + 1, active_section);
                    }
                    "draw" => {
                        if let Some(item) = parse_draw_item(child) {
                            let sec_idx = self.ensure_section(active_section);
                            active_section = Some(sec_idx);
                            // Avoid duplicating section title as its immediate first heading
                            let is_dup_sec_title = match &item {
                                XfaItem::Heading { text, .. } => {
                                    self.sections[sec_idx].items.is_empty()
                                        && self.sections[sec_idx]
                                            .title
                                            .eq_ignore_ascii_case(text.trim())
                                }
                                _ => false,
                            };
                            if !is_dup_sec_title {
                                self.sections[sec_idx].items.push(item);
                            }
                        }
                    }
                    "field" => {
                        let raw_fname = child.attr("name").unwrap_or("").trim();
                        let dup_total = sibling_counts.get(raw_fname).copied().unwrap_or(1);
                        let dup_idx = if !raw_fname.is_empty() {
                            let e = sibling_seen.entry(raw_fname.to_string()).or_insert(0);
                            let cur = *e;
                            *e += 1;
                            cur
                        } else {
                            0
                        };
                        let sec_idx = self.ensure_section(active_section);
                        active_section = Some(sec_idx);
                        self.parse_field(child, path, sec_idx, dup_total > 1, dup_idx);
                    }
                    "exclGroup" => {
                        let raw_gname = child.attr("name").unwrap_or("").trim();
                        let dup_total = sibling_counts.get(raw_gname).copied().unwrap_or(1);
                        let dup_idx = if !raw_gname.is_empty() {
                            let e = sibling_seen.entry(raw_gname.to_string()).or_insert(0);
                            let cur = *e;
                            *e += 1;
                            cur
                        } else {
                            0
                        };
                        let sec_idx = self.ensure_section(active_section);
                        active_section = Some(sec_idx);
                        self.parse_excl_group(child, path, sec_idx, dup_total > 1, dup_idx);
                    }
                    _ => {}
                }
            }

            for _ in 0..pushed_len {
                path.pop();
            }
        }
    }

    fn count_dataset_children(&self, parent_path: &[String], child_local: &str) -> usize {
        let Some(root) = self.data_root else {
            return 0;
        };
        let Some(parent_el) = resolve_data_element(root, parent_path) else {
            return 0;
        };
        parent_el.children_named(child_local).count()
    }

    fn alloc_unique_field_name(&mut self, base: &str) -> String {
        let count = self.used_field_names.entry(base.to_string()).or_insert(0);
        *count += 1;
        if *count == 1 {
            base.to_string()
        } else {
            format!("{base}[{}]", *count - 1)
        }
    }

    fn parse_field(
        &mut self,
        field_el: &XmlElement,
        parent_path: &[String],
        sec_idx: usize,
        has_dup_siblings: bool,
        dup_idx: usize,
    ) {
        if is_hidden_presence(field_el) {
            return;
        }

        // Determine UI widget type; skip non-fillable action buttons/barcodes/imageEdit
        let ui_el = field_el.first_child("ui");
        let ui_child = ui_el.and_then(|u| u.child_elements().next());
        let ui_kind = ui_child.map(|c| c.local.as_str()).unwrap_or("textEdit");

        if matches!(ui_kind, "button" | "barcode" | "imageEdit") {
            return;
        }

        let mut multiline = false;
        let mut password = false;
        let mut comb = false;
        let mut max_len: Option<u32> = None;
        let mut editable = false;
        let mut multi_select = false;
        let mut input_hint: Option<String> = None;

        let field_type = match ui_kind {
            "signature" => {
                input_hint = Some("signature".into());
                FormFieldType::Signature
            }
            "checkButton" => FormFieldType::Checkbox,
            "choiceList" => {
                let open = ui_child.and_then(|c| c.attr("open")).unwrap_or("userControl");
                let text_entry = ui_child.and_then(|c| c.attr("textEntry")).unwrap_or("0") == "1";
                match open {
                    "multiSelect" => {
                        multi_select = true;
                        FormFieldType::Listbox
                    }
                    "always" => FormFieldType::Listbox,
                    _ => {
                        editable = text_entry;
                        FormFieldType::Dropdown
                    }
                }
            }
            "dateTimeEdit" => {
                input_hint = Some("date".into());
                FormFieldType::Text
            }
            "numericEdit" => {
                input_hint = Some("number".into());
                FormFieldType::Text
            }
            "passwordEdit" => {
                password = true;
                FormFieldType::Text
            }
            _ => {
                if let Some(te) = ui_child {
                    multiline = te.attr("multiLine").unwrap_or("0") == "1";
                    if let Some(comb_el) = te.first_child("comb") {
                        comb = true;
                        if let Some(cells) = comb_el
                            .attr("numberOfCells")
                            .and_then(|s| s.parse::<u32>().ok())
                            .filter(|&n| n > 0)
                        {
                            max_len = Some(cells);
                        }
                    }
                }
                FormFieldType::Text
            }
        };

        // Check <value><text maxChars="..."/> for max_len
        if max_len.is_none() {
            if let Some(val_el) = field_el.first_child("value") {
                if let Some(txt_el) = val_el.first_child("text") {
                    if let Some(mc) = txt_el
                        .attr("maxChars")
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|&n| n > 0)
                    {
                        max_len = Some(mc);
                    }
                }
            }
        }

        let bind_info = parse_bind_info(field_el);
        let raw_name = field_el.attr("name").unwrap_or("").trim();
        let data_path = build_field_data_path(
            parent_path,
            raw_name,
            &bind_info,
            has_dup_siblings,
            dup_idx,
            self.field_counter + 1,
        );

        let base_som_name = if !data_path.is_empty() {
            data_path.join(".")
        } else if !raw_name.is_empty() {
            raw_name.to_string()
        } else {
            format!("field_{}", self.field_counter + 1)
        };
        let unique_name = self.alloc_unique_field_name(&base_som_name);

        let caption_text = extract_caption_text(field_el);
        let tooltip = extract_tooltip(field_el);
        let label = caption_text
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if !raw_name.is_empty() {
                    Some(humanize_identifier(raw_name))
                } else {
                    None
                }
            })
            .or_else(|| tooltip.clone())
            .unwrap_or_else(|| format!("Field {}", self.field_counter + 1));

        let access = field_el.attr("access").unwrap_or("open");
        let read_only = matches!(access, "readOnly" | "protected" | "nonInteractive")
            || field_type == FormFieldType::Signature;
        let required = field_el
            .first_child("validate")
            .and_then(|v| v.attr("nullTest"))
            .map(|nt| nt.eq_ignore_ascii_case("error"))
            .unwrap_or(false);
        let alignment = parse_para_align(field_el);

        // Extract choice options or checkbox on/off values from <items>
        let (choice_options, on_value, off_value) = match field_type {
            FormFieldType::Dropdown | FormFieldType::Listbox => {
                (extract_choice_options(field_el), None, None)
            }
            FormFieldType::Checkbox => {
                let (on_v, off_v) = extract_checkbox_states(field_el);
                (Vec::new(), Some(on_v), Some(off_v))
            }
            _ => (Vec::new(), None, None),
        };

        // Resolve value from <xfa:datasets><xfa:data> first, falling back to template <value>
        let dataset_el = self
            .data_root
            .and_then(|root| resolve_data_element(root, &data_path));

        let value = match field_type {
            FormFieldType::Checkbox => {
                let raw = dataset_el
                    .map(|e| e.text_content().trim().to_string())
                    .or_else(|| extract_template_value_text(field_el))
                    .unwrap_or_default();
                let on_v = on_value.as_deref().unwrap_or("1");
                let off_v = off_value.as_deref().unwrap_or("0");
                let checked = is_checkbox_value_on(&raw, on_v, off_v);
                FormFieldValue::Bool(checked)
            }
            FormFieldType::Dropdown => {
                let raw = dataset_el
                    .map(|e| e.text_content().trim().to_string())
                    .or_else(|| extract_template_value_text(field_el))
                    .unwrap_or_default();
                FormFieldValue::Choice(raw)
            }
            FormFieldType::Listbox if multi_select => {
                let vals = if let Some(ds_el) = dataset_el {
                    extract_multi_values_from_data(ds_el)
                } else {
                    extract_template_value_text(field_el)
                        .map(|s| {
                            s.split('\n')
                                .map(|line| line.trim().to_string())
                                .filter(|line| !line.is_empty())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                FormFieldValue::MultiChoice(vals)
            }
            FormFieldType::Listbox => {
                let raw = dataset_el
                    .map(|e| e.text_content().trim().to_string())
                    .or_else(|| extract_template_value_text(field_el))
                    .unwrap_or_default();
                FormFieldValue::Choice(raw)
            }
            FormFieldType::Text => {
                let raw = dataset_el
                    .map(|e| e.text_content())
                    .or_else(|| extract_template_value_text(field_el))
                    .unwrap_or_default();
                FormFieldValue::Text(raw)
            }
            FormFieldType::Signature | FormFieldType::Radio | FormFieldType::Button => {
                FormFieldValue::None
            }
        };

        self.field_counter += 1;
        let field_id = format!("xfa-f-{}", self.field_counter);
        let section_id = self.sections[sec_idx].id.clone();
        let section_title = self.sections[sec_idx].title.clone();

        self.fields.push(XfaField {
            id: field_id.clone(),
            name: unique_name,
            data_path,
            label,
            tooltip: tooltip.filter(|t| !t.is_empty()),
            section_id,
            section_title,
            field_type,
            value,
            read_only,
            required,
            multiline,
            password,
            comb,
            max_len,
            editable,
            multi_select,
            alignment,
            input_hint,
            on_value,
            off_value,
            choice_options,
        });
        self.sections[sec_idx]
            .items
            .push(XfaItem::FieldRef { field_id });
    }

    fn parse_excl_group(
        &mut self,
        group_el: &XmlElement,
        parent_path: &[String],
        sec_idx: usize,
        has_dup_siblings: bool,
        dup_idx: usize,
    ) {
        if is_hidden_presence(group_el) {
            return;
        }

        let mut options: Vec<FormChoiceOption> = Vec::new();
        let mut template_selected: Option<String> = extract_template_value_text(group_el);

        for (opt_idx, child_field) in group_el.children_named("field").enumerate() {
            if is_hidden_presence(child_field) {
                continue;
            }
            let child_name = child_field.attr("name").unwrap_or("").trim();
            let opt_label = extract_caption_text(child_field)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if !child_name.is_empty() {
                        humanize_identifier(child_name)
                    } else {
                        format!("Option {}", opt_idx + 1)
                    }
                });
            let (on_val, _off_val) = extract_checkbox_states_explicit(child_field);
            let export_value = on_val.unwrap_or_else(|| {
                if !child_name.is_empty() {
                    child_name.to_string()
                } else {
                    (opt_idx + 1).to_string()
                }
            });

            if template_selected.is_none() {
                if let Some(child_val) = extract_template_value_text(child_field) {
                    if child_val == export_value && !child_val.is_empty() {
                        template_selected = Some(export_value.clone());
                    }
                }
            }

            options.push(FormChoiceOption {
                label: opt_label,
                export_value,
            });
        }

        if options.is_empty() {
            return;
        }

        let bind_info = parse_bind_info(group_el);
        let raw_name = group_el.attr("name").unwrap_or("").trim();
        let data_path = build_field_data_path(
            parent_path,
            raw_name,
            &bind_info,
            has_dup_siblings,
            dup_idx,
            self.field_counter + 1,
        );

        let base_som_name = if !data_path.is_empty() {
            data_path.join(".")
        } else if !raw_name.is_empty() {
            raw_name.to_string()
        } else {
            format!("radio_group_{}", self.field_counter + 1)
        };
        let unique_name = self.alloc_unique_field_name(&base_som_name);

        let tooltip = extract_tooltip(group_el);
        let label = extract_caption_text(group_el)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if !raw_name.is_empty() {
                    Some(humanize_identifier(raw_name))
                } else {
                    None
                }
            })
            .or_else(|| tooltip.clone())
            .unwrap_or_else(|| format!("Selection {}", self.field_counter + 1));

        let access = group_el.attr("access").unwrap_or("open");
        let read_only = matches!(access, "readOnly" | "protected" | "nonInteractive");
        let required = group_el
            .first_child("validate")
            .and_then(|v| v.attr("nullTest"))
            .map(|nt| nt.eq_ignore_ascii_case("error"))
            .unwrap_or(false);

        let selected = self
            .data_root
            .and_then(|root| resolve_data_element(root, &data_path))
            .map(|e| e.text_content().trim().to_string())
            .or(template_selected)
            .unwrap_or_default();

        self.field_counter += 1;
        let field_id = format!("xfa-f-{}", self.field_counter);
        let section_id = self.sections[sec_idx].id.clone();
        let section_title = self.sections[sec_idx].title.clone();

        self.fields.push(XfaField {
            id: field_id.clone(),
            name: unique_name,
            data_path,
            label,
            tooltip: tooltip.filter(|t| !t.is_empty()),
            section_id,
            section_title,
            field_type: FormFieldType::Radio,
            value: FormFieldValue::Choice(selected),
            read_only,
            required,
            multiline: false,
            password: false,
            comb: false,
            max_len: None,
            editable: false,
            multi_select: false,
            alignment: TextFieldAlign::Left,
            input_hint: None,
            on_value: None,
            off_value: None,
            choice_options: options,
        });
        self.sections[sec_idx]
            .items
            .push(XfaItem::FieldRef { field_id });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BindMatch {
    Normal,
    None,
    DataRef(Vec<String>),
}

#[derive(Debug, Clone)]
struct BindInfo {
    match_kind: BindMatch,
}

fn parse_bind_info(el: &XmlElement) -> BindInfo {
    let Some(bind_el) = el.first_child("bind") else {
        return BindInfo {
            match_kind: BindMatch::Normal,
        };
    };
    match bind_el.attr("match").unwrap_or("once") {
        "none" => BindInfo {
            match_kind: BindMatch::None,
        },
        "dataRef" => {
            if let Some(r) = bind_el.attr("ref") {
                let segs = parse_som_ref(r);
                if !segs.is_empty() {
                    return BindInfo {
                        match_kind: BindMatch::DataRef(segs),
                    };
                }
            }
            BindInfo {
                match_kind: BindMatch::Normal,
            }
        }
        _ => BindInfo {
            match_kind: BindMatch::Normal,
        },
    }
}

fn parse_som_ref(som: &str) -> Vec<String> {
    let trimmed = som.trim();
    let stripped = trimmed
        .strip_prefix("$record.")
        .or_else(|| trimmed.strip_prefix("$data."))
        .or_else(|| trimmed.strip_prefix("$."))
        .or_else(|| trimmed.strip_prefix('$'))
        .unwrap_or(trimmed);
    stripped
        .split('.')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "*" && *s != "record" && *s != "data")
        .map(|s| s.to_string())
        .collect()
}

fn build_field_data_path(
    parent_path: &[String],
    raw_name: &str,
    bind: &BindInfo,
    has_dup_siblings: bool,
    dup_idx: usize,
    fallback_num: usize,
) -> Vec<String> {
    match &bind.match_kind {
        BindMatch::DataRef(segs) => segs.clone(),
        BindMatch::None => {
            let mut p = parent_path.to_vec();
            let seg = if !raw_name.is_empty() {
                if has_dup_siblings {
                    format!("{raw_name}[{dup_idx}]")
                } else {
                    raw_name.to_string()
                }
            } else {
                format!("field_{fallback_num}")
            };
            p.push(seg);
            p
        }
        BindMatch::Normal => {
            let mut p = parent_path.to_vec();
            if !raw_name.is_empty() {
                if has_dup_siblings {
                    p.push(format!("{raw_name}[{dup_idx}]"));
                } else {
                    p.push(raw_name.to_string());
                }
            } else {
                p.push(format!("field_{fallback_num}"));
            }
            p
        }
    }
}

fn parse_occur(el: &XmlElement) -> (usize, Option<usize>, usize) {
    let Some(occur) = el.first_child("occur") else {
        return (1, Some(1), 1);
    };
    let min_v = occur
        .attr("min")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1);
    let max_v = match occur.attr("max") {
        Some("-1") => None,
        Some(s) => s.parse::<usize>().ok().or(Some(1)),
        None => Some(1),
    };
    let init_v = occur
        .attr("initial")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(min_v);
    (min_v, max_v, init_v)
}

fn is_hidden_presence(el: &XmlElement) -> bool {
    matches!(
        el.attr("presence"),
        Some("hidden") | Some("invisible") | Some("inactive")
    )
}

fn extract_subform_desc_title(sf: &XmlElement) -> Option<String> {
    let desc = sf.first_child("desc")?;
    for txt in desc.children_named("text") {
        if txt
            .attr("name")
            .map(|n| n.eq_ignore_ascii_case("title"))
            .unwrap_or(false)
        {
            let val = txt.text_content().trim().to_string();
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn has_meaningful_subform_content(sf: &XmlElement) -> bool {
    for child in sf.child_elements() {
        match child.local.as_str() {
            "field" | "exclGroup" => {
                if !is_hidden_presence(child) {
                    return true;
                }
            }
            "subform" | "area" | "subformSet" => {
                if !is_hidden_presence(child) && has_meaningful_subform_content(child) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn has_human_section_name(raw_name: &str) -> bool {
    if raw_name.is_empty() {
        return false;
    }
    let lower = raw_name.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "form" | "form1" | "page" | "page1" | "subform" | "subform1" | "untitled" | "body" | "root"
    ) && !lower.starts_with("untitled")
        && !lower.starts_with("#subform")
}

fn extract_leading_heading(sf: &XmlElement) -> Option<String> {
    for child in sf.child_elements() {
        match child.local.as_str() {
            "draw" => {
                if let Some(XfaItem::Heading { text, .. }) = parse_draw_item(child) {
                    return Some(text);
                }
                return None;
            }
            "field" | "exclGroup" | "subform" => return None,
            _ => {}
        }
    }
    None
}

fn parse_draw_item(draw_el: &XmlElement) -> Option<XfaItem> {
    if is_hidden_presence(draw_el) {
        return None;
    }
    let val_el = draw_el.first_child("value")?;
    if val_el.first_child("line").is_some() {
        return Some(XfaItem::Divider);
    }

    let raw_text = if let Some(t) = val_el.first_child("text") {
        t.text_content()
    } else if let Some(ex) = val_el.first_child("exData") {
        ex.rich_text_content()
    } else {
        return None;
    };

    let cleaned = collapse_rich_whitespace(&raw_text);
    if cleaned.is_empty() {
        return None;
    }

    let font_el = draw_el.first_child("font");
    let font_pt = font_el
        .and_then(|f| f.attr("size"))
        .and_then(parse_xfa_measurement_pt)
        .unwrap_or(10.0);
    let is_bold = font_el
        .and_then(|f| f.attr("weight"))
        .map(|w| w.eq_ignore_ascii_case("bold"))
        .unwrap_or(false);

    if font_pt >= 15.0 {
        Some(XfaItem::Heading {
            text: cleaned,
            level: 1,
        })
    } else if font_pt >= 12.0 || (is_bold && cleaned.len() <= 90 && !cleaned.contains('\n')) {
        Some(XfaItem::Heading {
            text: cleaned,
            level: 2,
        })
    } else {
        Some(XfaItem::Text { text: cleaned })
    }
}

fn parse_xfa_measurement_pt(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(num) = s.strip_suffix("pt") {
        num.trim().parse::<f32>().ok()
    } else if let Some(num) = s.strip_suffix("in") {
        num.trim().parse::<f32>().ok().map(|v| v * 72.0)
    } else if let Some(num) = s.strip_suffix("mm") {
        num.trim().parse::<f32>().ok().map(|v| v * 2.83465)
    } else if let Some(num) = s.strip_suffix("cm") {
        num.trim().parse::<f32>().ok().map(|v| v * 28.3465)
    } else {
        s.parse::<f32>().ok()
    }
}

fn extract_caption_text(el: &XmlElement) -> Option<String> {
    let cap = el.first_child("caption")?;
    if is_hidden_presence(cap) {
        return None;
    }
    let val = cap.first_child("value")?;
    let raw = if let Some(t) = val.first_child("text") {
        t.text_content()
    } else if let Some(ex) = val.first_child("exData") {
        ex.rich_text_content()
    } else {
        return None;
    };
    let cleaned = collapse_rich_whitespace(&raw);
    let cleaned = cleaned.trim().trim_end_matches(':').trim().to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn extract_tooltip(el: &XmlElement) -> Option<String> {
    let assist = el.first_child("assist")?;
    if let Some(tt) = assist.first_child("toolTip") {
        let cleaned = collapse_rich_whitespace(&tt.text_content());
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    if let Some(sp) = assist.first_child("speak") {
        let cleaned = collapse_rich_whitespace(&sp.text_content());
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

fn parse_para_align(el: &XmlElement) -> TextFieldAlign {
    match el.first_child("para").and_then(|p| p.attr("hAlign")) {
        Some("center") => TextFieldAlign::Center,
        Some("right") => TextFieldAlign::Right,
        _ => TextFieldAlign::Left,
    }
}

fn extract_items_list(items_el: &XmlElement) -> Vec<String> {
    items_el
        .child_elements()
        .map(|c| c.text_content().trim().to_string())
        .collect()
}

fn extract_choice_options(field_el: &XmlElement) -> Vec<FormChoiceOption> {
    let mut display_items: Option<Vec<String>> = None;
    let mut save_items: Option<Vec<String>> = None;

    for items_el in field_el.children_named("items") {
        let is_save = items_el.attr("save").unwrap_or("0") == "1";
        let list = extract_items_list(items_el);
        if is_save {
            save_items = Some(list);
        } else if display_items.is_none() {
            display_items = Some(list);
        }
    }

    match (display_items, save_items) {
        (Some(labels), Some(values)) => {
            let count = labels.len().max(values.len());
            (0..count)
                .map(|i| {
                    let label = labels
                        .get(i)
                        .cloned()
                        .or_else(|| values.get(i).cloned())
                        .unwrap_or_default();
                    let export_value = values
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| label.clone());
                    FormChoiceOption {
                        label,
                        export_value,
                    }
                })
                .collect()
        }
        (Some(labels), None) => labels
            .into_iter()
            .map(|s| FormChoiceOption {
                label: s.clone(),
                export_value: s,
            })
            .collect(),
        (None, Some(values)) => values
            .into_iter()
            .map(|s| FormChoiceOption {
                label: s.clone(),
                export_value: s,
            })
            .collect(),
        (None, None) => Vec::new(),
    }
}

fn extract_checkbox_states_explicit(field_el: &XmlElement) -> (Option<String>, Option<String>) {
    let mut preferred: Option<Vec<String>> = None;
    for items_el in field_el.children_named("items") {
        let list = extract_items_list(items_el);
        if !list.is_empty() {
            if items_el.attr("save").unwrap_or("0") == "1" {
                preferred = Some(list);
                break;
            }
            if preferred.is_none() {
                preferred = Some(list);
            }
        }
    }
    match preferred {
        Some(list) => (
            list.first().filter(|s| !s.is_empty()).cloned(),
            list.get(1).cloned(),
        ),
        None => (None, None),
    }
}

fn extract_checkbox_states(field_el: &XmlElement) -> (String, String) {
    let (on_opt, off_opt) = extract_checkbox_states_explicit(field_el);
    let on_v = on_opt.unwrap_or_else(|| "1".to_string());
    let off_v = off_opt.unwrap_or_else(|| "0".to_string());
    (on_v, off_v)
}

fn is_checkbox_value_on(raw: &str, on_val: &str, off_val: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == on_val {
        return true;
    }
    if trimmed == off_val {
        return false;
    }
    !trimmed.eq_ignore_ascii_case("off")
        && !trimmed.eq_ignore_ascii_case("false")
        && trimmed != "0"
}

fn extract_template_value_text(el: &XmlElement) -> Option<String> {
    let val = el.first_child("value")?;
    for child in val.child_elements() {
        if child.local == "exData" {
            let s = child.rich_text_content();
            if !s.is_empty() {
                return Some(s);
            }
        } else {
            let s = child.text_content();
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn extract_multi_values_from_data(ds_el: &XmlElement) -> Vec<String> {
    let value_children: Vec<String> = ds_el
        .children_named("value")
        .map(|c| c.text_content().trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !value_children.is_empty() {
        return value_children;
    }
    let raw = ds_el.text_content();
    raw.split('\n')
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

fn humanize_identifier(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .trim_start_matches("txt")
        .trim_start_matches("chk")
        .trim_start_matches("cbx")
        .trim_start_matches("ddl")
        .trim_start_matches("rdo");
    let source = if cleaned.is_empty()
        || cleaned
            .chars()
            .next()
            .map(|c| !c.is_ascii_uppercase() && c != '_' && c != '-')
            .unwrap_or(true)
    {
        raw.trim()
    } else {
        cleaned
    };

    let mut out = String::new();
    let mut prev_lower = false;
    let mut prev_space = true;
    for ch in source.chars() {
        if ch == '_' || ch == '-' || ch == '.' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower && !prev_space {
            out.push(' ');
            prev_space = true;
        }
        if prev_space {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            prev_space = false;
        } else {
            out.push(ch);
        }
        prev_lower = ch.is_ascii_lowercase();
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------------------
// Datasets Path Lookup & Mutation
// ---------------------------------------------------------------------------

fn split_segment_index(seg: &str) -> (&str, usize) {
    if let Some(open) = seg.rfind('[') {
        if let Some(close) = seg.rfind(']') {
            if close > open {
                if let Ok(idx) = seg[open + 1..close].parse::<usize>() {
                    return (&seg[..open], idx);
                }
            }
        }
    }
    (seg, 0)
}

fn resolve_data_element<'a>(data_root: &'a XmlElement, path: &[String]) -> Option<&'a XmlElement> {
    if path.is_empty() {
        return Some(data_root);
    }
    if let Some(found) = walk_data_path(data_root, path) {
        return Some(found);
    }
    // Fallback: if <xfa:data> has a single root wrapper with a different tag name than path[0]
    let top_children: Vec<&XmlElement> = data_root.child_elements().collect();
    if top_children.len() == 1 && path.len() >= 2 {
        let (first_name, _) = split_segment_index(&path[0]);
        if top_children[0].local != first_name {
            if let Some(found) = walk_data_path(top_children[0], &path[1..]) {
                return Some(found);
            }
        }
    }
    None
}

fn walk_data_path<'a>(mut cur: &'a XmlElement, path: &[String]) -> Option<&'a XmlElement> {
    for seg in path {
        let (name, idx) = split_segment_index(seg);
        cur = cur.child_elements().filter(|c| c.local == name).nth(idx)?;
    }
    Some(cur)
}

fn ensure_data_element_mut<'a>(
    data_root: &'a mut XmlElement,
    path: &[String],
) -> &'a mut XmlElement {
    if path.is_empty() {
        return data_root;
    }

    // Check whether <xfa:data> already uses a single root wrapper with a different name
    // that matches path[1]
    let use_existing_wrapper = {
        let top_children: Vec<&XmlElement> = data_root.child_elements().collect();
        if top_children.len() == 1 && path.len() >= 2 {
            let (first_name, _) = split_segment_index(&path[0]);
            let (second_name, _) = split_segment_index(&path[1]);
            top_children[0].local != first_name
                && top_children[0].children_named(second_name).next().is_some()
        } else {
            false
        }
    };

    if use_existing_wrapper {
        let wrapper = data_root
            .child_elements_mut()
            .next()
            .expect("single top child exists");
        return ensure_path_under_mut(wrapper, &path[1..]);
    }

    ensure_path_under_mut(data_root, path)
}

fn ensure_path_under_mut<'a>(
    mut cur: &'a mut XmlElement,
    path: &[String],
) -> &'a mut XmlElement {
    for seg in path {
        let (name, idx) = split_segment_index(seg);
        let existing_count = cur.children_named(name).count();
        for _ in existing_count..=idx {
            cur.children
                .push(XmlNode::Element(XmlElement::new_element(name)));
        }
        cur = cur
            .child_elements_mut()
            .filter(|c| c.local == name)
            .nth(idx)
            .expect("created indexed element");
    }
    cur
}

fn apply_value_to_data_element(
    target: &mut XmlElement,
    field: &XfaField,
    new_val: &FormFieldValue,
) {
    match (field.field_type, new_val) {
        (FormFieldType::Text, FormFieldValue::Text(s)) => {
            target.set_text(s);
        }
        (FormFieldType::Checkbox, FormFieldValue::Bool(checked)) => {
            let on_v = field.on_value.as_deref().unwrap_or("1");
            let off_v = field.off_value.as_deref().unwrap_or("0");
            target.set_text(if *checked { on_v } else { off_v });
        }
        (FormFieldType::Radio | FormFieldType::Dropdown, FormFieldValue::Choice(s)) => {
            let resolved = resolve_xfa_choice_export(&field.choice_options, s);
            target.set_text(&resolved);
        }
        (FormFieldType::Listbox, FormFieldValue::Choice(s)) => {
            let resolved = resolve_xfa_choice_export(&field.choice_options, s);
            target.set_text(&resolved);
        }
        (FormFieldType::Listbox, FormFieldValue::MultiChoice(vals)) => {
            target.children.clear();
            for v in vals {
                let resolved = resolve_xfa_choice_export(&field.choice_options, v);
                let mut val_el = XmlElement::new_element("value");
                val_el.set_text(&resolved);
                target.children.push(XmlNode::Element(val_el));
            }
        }
        (_, FormFieldValue::Text(s)) => target.set_text(s),
        (_, FormFieldValue::Choice(s)) => target.set_text(s),
        _ => {}
    }
}

fn resolve_xfa_choice_export(options: &[FormChoiceOption], selected: &str) -> String {
    for opt in options {
        if opt.export_value == selected {
            return opt.export_value.clone();
        }
    }
    for opt in options {
        if opt.label == selected {
            return opt.export_value.clone();
        }
    }
    selected.to_string()
}

fn resolve_xfa_choice_label(options: &[FormChoiceOption], selected: &str) -> String {
    for opt in options {
        if opt.export_value == selected || opt.label == selected {
            return opt.label.clone();
        }
    }
    selected.to_string()
}

// ---------------------------------------------------------------------------
// Editable Dynamic XFA Incremental Update Export
// ---------------------------------------------------------------------------

/// Applies field updates to a Dynamic XFA PDF by rewriting `<xfa:datasets><xfa:data>`
/// and appending a spec-compliant PDF incremental update.
pub(crate) fn apply_xfa_updates(
    raw_pdf: &[u8],
    doc: &Document,
    updates: &[FormFieldUpdate],
) -> Result<Vec<u8>, PdfError> {
    if updates.is_empty() {
        return Ok(raw_pdf.to_vec());
    }

    let xfa_doc = extract_xfa_form(doc, false)
        .ok_or_else(|| PdfError::FormUpdate("no parseable XFA template found in PDF".into()))?;
    let storage = read_xfa_storage(doc)
        .ok_or_else(|| PdfError::FormUpdate("missing /AcroForm /XFA stream".into()))?;

    let mut update_map: HashMap<&str, &FormFieldValue> = HashMap::new();
    for u in updates {
        update_map.insert(u.field_name.as_str(), &u.value);
    }

    let matching_fields: Vec<(&XfaField, &FormFieldValue)> = xfa_doc
        .fields
        .iter()
        .filter(|f| !f.read_only && f.field_type != FormFieldType::Signature)
        .filter_map(|f| update_map.get(f.name.as_str()).map(|v| (f, *v)))
        .collect();

    if matching_fields.is_empty() {
        return Ok(raw_pdf.to_vec());
    }

    let mut next_obj_num = next_available_obj_num(doc);
    let mut new_objects: BTreeMap<u32, (u16, Object)> = BTreeMap::new();

    match storage {
        XfaStorage::PacketArray {
            datasets_xml,
            datasets_obj_id,
            ..
        } => {
            let mut datasets_el = datasets_xml
                .as_deref()
                .and_then(parse_xml_root)
                .unwrap_or_else(new_empty_datasets_element);

            if find_data_root_mut(&mut datasets_el).is_none() {
                datasets_el
                    .children
                    .push(XmlNode::Element(XmlElement::new_element("xfa:data")));
            }
            let data_root = find_data_root_mut(&mut datasets_el)
                .ok_or_else(|| PdfError::FormUpdate("failed to create xfa:data root".into()))?;

            for (field, val) in matching_fields {
                if field.data_path.is_empty() {
                    continue;
                }
                let target = ensure_data_element_mut(data_root, &field.data_path);
                apply_value_to_data_element(target, field, val);
            }

            let mut updated_xml = String::new();
            serialize_xml_element(&datasets_el, &mut updated_xml);
            let xml_bytes = updated_xml.into_bytes();

            let mut stream_dict = Dictionary::new();
            stream_dict.set("Length", Object::Integer(xml_bytes.len() as i64));
            let new_stream = Object::Stream(Stream::new(stream_dict, xml_bytes));

            if let Some(ds_oid) = datasets_obj_id {
                new_objects.insert(ds_oid.0, (ds_oid.1, new_stream));
            } else {
                // No datasets packet existed yet: allocate a new stream and splice it into /AcroForm /XFA
                let ds_num = next_obj_num;
                next_obj_num += 1;
                new_objects.insert(ds_num, (0, new_stream));

                let catalog = doc
                    .catalog()
                    .map_err(|e| PdfError::FormUpdate(format!("missing Catalog: {e}")))?;
                let root_ref = doc
                    .trailer
                    .get(b"Root")
                    .ok()
                    .and_then(|o| o.as_reference().ok())
                    .ok_or_else(|| PdfError::FormUpdate("missing /Root in trailer".into()))?;

                let mut af_dict = resolve_dict_dict(doc, catalog, b"AcroForm")
                    .cloned()
                    .ok_or(PdfError::NoAcroForm)?;
                let mut xfa_arr = resolve_dict_array(doc, &af_dict, b"XFA")
                    .map(|s| s.to_vec())
                    .unwrap_or_default();

                // Insert before "postamble" if present, otherwise append
                let insert_pos = find_packet_pair_index(&xfa_arr, doc, "postamble")
                    .unwrap_or(xfa_arr.len());
                xfa_arr.insert(
                    insert_pos,
                    Object::String(b"datasets".to_vec(), lopdf::StringFormat::Literal),
                );
                xfa_arr.insert(insert_pos + 1, Object::Reference((ds_num, 0)));
                af_dict.set("XFA", Object::Array(xfa_arr));

                match catalog.get(b"AcroForm") {
                    Ok(Object::Reference(af_id)) => {
                        new_objects.insert(af_id.0, (af_id.1, Object::Dictionary(af_dict)));
                    }
                    _ => {
                        let mut new_catalog = catalog.clone();
                        new_catalog.set("AcroForm", Object::Dictionary(af_dict));
                        new_objects.insert(
                            root_ref.0,
                            (root_ref.1, Object::Dictionary(new_catalog)),
                        );
                    }
                }
            }
        }
        XfaStorage::SingleStream {
            xdp_xml,
            stream_obj_id,
        } => {
            let mut root_el = parse_xml_root(&xdp_xml)
                .ok_or_else(|| PdfError::FormUpdate("failed to parse XDP XML stream".into()))?;

            let has_ds = find_descendant_by_local(&root_el, "datasets").is_some();
            if !has_ds {
                root_el
                    .children
                    .push(XmlNode::Element(new_empty_datasets_element()));
            }
            let ds_el = find_descendant_by_local_mut(&mut root_el, "datasets")
                .ok_or_else(|| PdfError::FormUpdate("failed to locate xfa:datasets in XDP".into()))?;
            if find_data_root_mut(ds_el).is_none() {
                ds_el
                    .children
                    .push(XmlNode::Element(XmlElement::new_element("xfa:data")));
            }
            let data_root = find_data_root_mut(ds_el)
                .ok_or_else(|| PdfError::FormUpdate("failed to create xfa:data root".into()))?;

            for (field, val) in matching_fields {
                if field.data_path.is_empty() {
                    continue;
                }
                let target = ensure_data_element_mut(data_root, &field.data_path);
                apply_value_to_data_element(target, field, val);
            }

            let mut updated_xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
            serialize_xml_element(&root_el, &mut updated_xml);
            let xml_bytes = updated_xml.into_bytes();

            let mut stream_dict = Dictionary::new();
            stream_dict.set("Length", Object::Integer(xml_bytes.len() as i64));
            let new_stream = Object::Stream(Stream::new(stream_dict, xml_bytes));

            if let Some(oid) = stream_obj_id {
                new_objects.insert(oid.0, (oid.1, new_stream));
            } else {
                let new_id = next_obj_num;
                next_obj_num += 1;
                new_objects.insert(new_id, (0, new_stream));

                let catalog = doc
                    .catalog()
                    .map_err(|e| PdfError::FormUpdate(format!("missing Catalog: {e}")))?;
                let root_ref = doc
                    .trailer
                    .get(b"Root")
                    .ok()
                    .and_then(|o| o.as_reference().ok())
                    .ok_or_else(|| PdfError::FormUpdate("missing /Root in trailer".into()))?;
                let mut af_dict = resolve_dict_dict(doc, catalog, b"AcroForm")
                    .cloned()
                    .ok_or(PdfError::NoAcroForm)?;
                af_dict.set("XFA", Object::Reference((new_id, 0)));
                match catalog.get(b"AcroForm") {
                    Ok(Object::Reference(af_id)) => {
                        new_objects.insert(af_id.0, (af_id.1, Object::Dictionary(af_dict)));
                    }
                    _ => {
                        let mut new_catalog = catalog.clone();
                        new_catalog.set("AcroForm", Object::Dictionary(af_dict));
                        new_objects.insert(
                            root_ref.0,
                            (root_ref.1, Object::Dictionary(new_catalog)),
                        );
                    }
                }
            }
        }
    }

    append_incremental_update(raw_pdf, doc, new_objects, next_obj_num)
}

fn new_empty_datasets_element() -> XmlElement {
    let mut ds = XmlElement::new_element("xfa:datasets");
    ds.attrs.push((
        "xmlns:xfa".to_string(),
        "http://www.xfa.org/schema/xfa-data/1.0/".to_string(),
    ));
    ds.children
        .push(XmlNode::Element(XmlElement::new_element("xfa:data")));
    ds
}

fn find_descendant_by_local_mut<'a>(
    el: &'a mut XmlElement,
    target: &str,
) -> Option<&'a mut XmlElement> {
    if el.local == target {
        return Some(el);
    }
    for child in el.child_elements_mut() {
        if let Some(found) = find_descendant_by_local_mut(child, target) {
            return Some(found);
        }
    }
    None
}

fn find_packet_pair_index(arr: &[Object], doc: &Document, target_key: &str) -> Option<usize> {
    let mut i = 0;
    while i + 1 < arr.len() {
        let key = match resolve_object(doc, &arr[i]) {
            Some(Object::String(bytes, _)) => String::from_utf8_lossy(bytes).into_owned(),
            Some(Object::Name(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            _ => String::new(),
        };
        if key == target_key {
            return Some(i);
        }
        i += 2;
    }
    None
}

// ---------------------------------------------------------------------------
// Flattened Standalone Multi-Page PDF Renderer for Dynamic XFA
// ---------------------------------------------------------------------------

/// Renders a Dynamic XFA form (with optional user edits applied) into a clean,
/// standalone multi-page standard PDF (US Letter 612x792 pt) with no `/AcroForm`
/// or `/XFA` streams, so any PDF viewer displays the completed document reliably.
pub(crate) fn flatten_xfa_to_pdf(
    doc: &Document,
    updates: &[FormFieldUpdate],
) -> Result<Vec<u8>, PdfError> {
    let mut xfa = extract_xfa_form(doc, false)
        .ok_or_else(|| PdfError::FormUpdate("no parseable XFA template found in PDF".into()))?;

    if !updates.is_empty() {
        let mut update_map: HashMap<&str, &FormFieldValue> = HashMap::new();
        for u in updates {
            update_map.insert(u.field_name.as_str(), &u.value);
        }
        for field in &mut xfa.fields {
            if let Some(new_val) = update_map.get(field.name.as_str()) {
                if !field.read_only && field.field_type != FormFieldType::Signature {
                    field.value = (*new_val).clone();
                }
            }
        }
    }

    let field_by_id: HashMap<&str, &XfaField> = xfa
        .fields
        .iter()
        .map(|f| (f.id.as_str(), f))
        .collect();

    const PAGE_W: f32 = 612.0;
    const PAGE_H: f32 = 792.0;
    const MARGIN_X: f32 = 48.0;
    const TOP_Y: f32 = PAGE_H - 52.0;
    const BOTTOM_Y: f32 = 54.0;
    const CONTENT_W: f32 = PAGE_W - MARGIN_X * 2.0;

    let mut pages_ops: Vec<String> = vec![String::new()];
    let mut cursor_y = TOP_Y;

    let ensure_space = |needed: f32, pages: &mut Vec<String>, y: &mut f32| {
        if *y - needed < BOTTOM_Y {
            pages.push(String::new());
            *y = TOP_Y;
        }
    };

    // Document Title Banner
    let doc_title = xfa
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Completed XFA Form".to_string());
    {
        let title_lines = wrap_multiline_text(&doc_title, CONTENT_W, 16.0, false);
        let ops = pages_ops.last_mut().unwrap();
        for line in &title_lines {
            let esc = encode_winansi_pdf_literal(line);
            ops.push_str(&format!(
                "BT /F2 16 Tf 0.11 0.14 0.19 rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                MARGIN_X,
                cursor_y - 14.0
            ));
            cursor_y -= 20.0;
        }
        let subtitle = match &xfa.xfa_version {
            Some(v) => format!("Flattened Dynamic XFA {v} Document"),
            None => "Flattened Dynamic XFA Document".to_string(),
        };
        let sub_esc = encode_winansi_pdf_literal(&subtitle);
        ops.push_str(&format!(
            "BT /F1 8.5 Tf 0.42 0.46 0.52 rg 1 0 0 1 {:.2} {:.2} Tm ({sub_esc}) Tj ET\n",
            MARGIN_X,
            cursor_y - 4.0
        ));
        cursor_y -= 14.0;
        ops.push_str(&format!(
            "q 0.80 0.84 0.88 RG 1.0 w {:.2} {:.2} m {:.2} {:.2} l S Q\n",
            MARGIN_X,
            cursor_y,
            MARGIN_X + CONTENT_W,
            cursor_y
        ));
        cursor_y -= 18.0;
    }

    for section in &xfa.sections {
        // Section header bar (keep with at least 48pt of following content)
        ensure_space(68.0, &mut pages_ops, &mut cursor_y);
        {
            let ops = pages_ops.last_mut().unwrap();
            let bar_h = 22.0;
            let bar_y = cursor_y - bar_h;
            ops.push_str(&format!(
                "q 0.94 0.96 0.98 rg {:.2} {:.2} {:.2} {:.2} re f \
                 0.22 0.45 0.72 rg {:.2} {:.2} 3.0 {:.2} re f Q\n",
                MARGIN_X, bar_y, CONTENT_W, bar_h, MARGIN_X, bar_y, bar_h
            ));
            let title_esc = encode_winansi_pdf_literal(&section.title);
            ops.push_str(&format!(
                "BT /F2 11 Tf 0.11 0.14 0.19 rg 1 0 0 1 {:.2} {:.2} Tm ({title_esc}) Tj ET\n",
                MARGIN_X + 10.0,
                bar_y + 7.0
            ));
            cursor_y = bar_y - 12.0;
        }

        for item in &section.items {
            match item {
                XfaItem::Heading { text, level } => {
                    let font_size = match level {
                        1 => 13.0,
                        2 => 11.5,
                        _ => 10.5,
                    };
                    let lines = wrap_multiline_text(text, CONTENT_W, font_size, false);
                    let needed = (lines.len() as f32) * (font_size + 4.0) + 8.0;
                    ensure_space(needed, &mut pages_ops, &mut cursor_y);
                    let ops = pages_ops.last_mut().unwrap();
                    for line in &lines {
                        let esc = encode_winansi_pdf_literal(line);
                        ops.push_str(&format!(
                            "BT /F2 {:.1} Tf 0.15 0.18 0.24 rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                            font_size,
                            MARGIN_X,
                            cursor_y - font_size
                        ));
                        cursor_y -= font_size + 4.0;
                    }
                    cursor_y -= 6.0;
                }
                XfaItem::Text { text } => {
                    let font_size = 9.5;
                    let lines = wrap_multiline_text(text, CONTENT_W, font_size, false);
                    let needed = (lines.len() as f32) * 13.0 + 6.0;
                    ensure_space(needed.min(PAGE_H - 140.0), &mut pages_ops, &mut cursor_y);
                    for line in &lines {
                        ensure_space(15.0, &mut pages_ops, &mut cursor_y);
                        let ops = pages_ops.last_mut().unwrap();
                        let esc = encode_winansi_pdf_literal(line);
                        ops.push_str(&format!(
                            "BT /F1 {:.1} Tf 0.28 0.32 0.38 rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                            font_size,
                            MARGIN_X,
                            cursor_y - font_size
                        ));
                        cursor_y -= 13.0;
                    }
                    cursor_y -= 5.0;
                }
                XfaItem::Divider => {
                    ensure_space(14.0, &mut pages_ops, &mut cursor_y);
                    let ops = pages_ops.last_mut().unwrap();
                    ops.push_str(&format!(
                        "q 0.85 0.88 0.91 RG 0.6 w {:.2} {:.2} m {:.2} {:.2} l S Q\n",
                        MARGIN_X,
                        cursor_y - 5.0,
                        MARGIN_X + CONTENT_W,
                        cursor_y - 5.0
                    ));
                    cursor_y -= 12.0;
                }
                XfaItem::FieldRef { field_id } => {
                    let Some(field) = field_by_id.get(field_id.as_str()).copied() else {
                        continue;
                    };
                    render_flattened_xfa_field(
                        field,
                        MARGIN_X,
                        CONTENT_W,
                        &mut pages_ops,
                        &mut cursor_y,
                        TOP_Y,
                        BOTTOM_Y,
                    );
                }
            }
        }
        cursor_y -= 8.0;
    }

    // Add page footers
    let total_pages = pages_ops.len();
    for (idx, ops) in pages_ops.iter_mut().enumerate() {
        let footer = format!("Page {} of {}", idx + 1, total_pages);
        let esc = encode_winansi_pdf_literal(&footer);
        let text_w = estimate_text_width(&footer, 8.0, false);
        ops.push_str(&format!(
            "q 0.88 0.90 0.92 RG 0.5 w {:.2} 38.0 m {:.2} 38.0 l S Q\n\
             BT /F1 8 Tf 0.45 0.49 0.55 rg 1 0 0 1 {:.2} 26.0 Tm ({esc}) Tj ET\n",
            MARGIN_X,
            MARGIN_X + CONTENT_W,
            PAGE_W - MARGIN_X - text_w
        ));
    }

    build_standard_pdf_from_page_streams(pages_ops, PAGE_W, PAGE_H)
}

fn render_flattened_xfa_field(
    field: &XfaField,
    margin_x: f32,
    content_w: f32,
    pages_ops: &mut Vec<String>,
    cursor_y: &mut f32,
    top_y: f32,
    bottom_y: f32,
) {
    let ensure = |needed: f32, pages: &mut Vec<String>, y: &mut f32| {
        if *y - needed < bottom_y {
            pages.push(String::new());
            *y = top_y;
        }
    };

    let req_suffix = if field.required { " *" } else { "" };
    let label_str = format!("{}{req_suffix}", field.label);

    match field.field_type {
        FormFieldType::Checkbox => {
            let checked = matches!(field.value, FormFieldValue::Bool(true));
            let label_lines = wrap_multiline_text(&label_str, content_w - 22.0, 9.5, false);
            let block_h = ((label_lines.len().max(1) as f32) * 13.0).max(16.0) + 6.0;
            ensure(block_h, pages_ops, cursor_y);
            let ops = pages_ops.last_mut().unwrap();

            let box_size = 11.0;
            let box_y = *cursor_y - box_size - 1.0;
            ops.push_str(&format!(
                "q 1 1 1 rg 0.45 0.50 0.58 RG 0.8 w {:.2} {:.2} {:.2} {:.2} re B Q\n",
                margin_x, box_y, box_size, box_size
            ));
            if checked {
                ops.push_str(&format!(
                    "BT /F4 10 Tf 0.10 0.32 0.58 rg 1 0 0 1 {:.2} {:.2} Tm (4) Tj ET\n",
                    margin_x + 1.5,
                    box_y + 2.0
                ));
            }

            let mut line_y = *cursor_y - 10.0;
            for line in &label_lines {
                let esc = encode_winansi_pdf_literal(line);
                ops.push_str(&format!(
                    "BT /F1 9.5 Tf 0.14 0.17 0.22 rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                    margin_x + 18.0,
                    line_y
                ));
                line_y -= 13.0;
            }
            *cursor_y -= block_h;
        }
        FormFieldType::Radio => {
            let selected = match &field.value {
                FormFieldValue::Choice(s) => s.as_str(),
                _ => "",
            };
            let label_lines = wrap_multiline_text(&label_str, content_w, 9.0, false);
            let needed = (label_lines.len() as f32) * 12.0
                + (field.choice_options.len().max(1) as f32) * 15.0
                + 10.0;
            ensure(needed.min(400.0), pages_ops, cursor_y);

            for line in &label_lines {
                ensure(14.0, pages_ops, cursor_y);
                let ops = pages_ops.last_mut().unwrap();
                let esc = encode_winansi_pdf_literal(line);
                ops.push_str(&format!(
                    "BT /F2 9 Tf 0.25 0.29 0.36 rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                    margin_x,
                    *cursor_y - 9.0
                ));
                *cursor_y -= 12.0;
            }
            *cursor_y -= 2.0;

            for opt in &field.choice_options {
                ensure(16.0, pages_ops, cursor_y);
                let ops = pages_ops.last_mut().unwrap();
                let is_sel = !selected.is_empty()
                    && (selected == opt.export_value || selected == opt.label);
                let cx = margin_x + 7.0;
                let cy = *cursor_y - 6.5;
                let r = 4.8;
                let k = r * 0.5523;
                // Outer circle
                ops.push_str(&format!(
                    "q 1 1 1 rg 0.45 0.50 0.58 RG 0.8 w \
                     {:.2} {:.2} m \
                     {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
                     {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
                     {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
                     {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c B Q\n",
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
                    cy
                ));
                if is_sel {
                    let ir = 2.4;
                    let ik = ir * 0.5523;
                    ops.push_str(&format!(
                        "q 0.10 0.32 0.58 rg \
                         {:.2} {:.2} m \
                         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
                         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
                         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
                         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c f Q\n",
                        cx + ir,
                        cy,
                        cx + ir,
                        cy + ik,
                        cx + ik,
                        cy + ir,
                        cx,
                        cy + ir,
                        cx - ik,
                        cy + ir,
                        cx - ir,
                        cy + ik,
                        cx - ir,
                        cy,
                        cx - ir,
                        cy - ik,
                        cx - ik,
                        cy - ir,
                        cx,
                        cy - ir,
                        cx + ik,
                        cy - ir,
                        cx + ir,
                        cy - ik,
                        cx + ir,
                        cy
                    ));
                }
                let opt_esc = encode_winansi_pdf_literal(&opt.label);
                ops.push_str(&format!(
                    "BT /F1 9.5 Tf 0.14 0.17 0.22 rg 1 0 0 1 {:.2} {:.2} Tm ({opt_esc}) Tj ET\n",
                    margin_x + 18.0,
                    *cursor_y - 10.0
                ));
                *cursor_y -= 15.0;
            }
            *cursor_y -= 6.0;
        }
        _ => {
            let display_val = match (&field.field_type, &field.value) {
                (FormFieldType::Signature, _) => "(Signature Field)".to_string(),
                (FormFieldType::Dropdown, FormFieldValue::Choice(s)) => {
                    resolve_xfa_choice_label(&field.choice_options, s)
                }
                (FormFieldType::Listbox, FormFieldValue::Choice(s)) => {
                    resolve_xfa_choice_label(&field.choice_options, s)
                }
                (FormFieldType::Listbox, FormFieldValue::MultiChoice(vals)) => vals
                    .iter()
                    .map(|v| resolve_xfa_choice_label(&field.choice_options, v))
                    .collect::<Vec<_>>()
                    .join(", "),
                (_, FormFieldValue::Text(s)) => {
                    if field.password {
                        "*".repeat(s.chars().count())
                    } else {
                        s.clone()
                    }
                }
                (_, FormFieldValue::Choice(s)) => s.clone(),
                _ => String::new(),
            };

            let label_lines = wrap_multiline_text(&label_str, content_w, 9.0, false);
            let value_font = if field.comb { "/F3" } else { "/F1" };
            let is_mono = field.comb;
            let value_lines = if display_val.is_empty() {
                vec![String::new()]
            } else {
                wrap_multiline_text(&display_val, content_w - 14.0, 10.0, is_mono)
            };

            let min_box_h = if field.multiline { 46.0 } else { 22.0 };
            let box_h = ((value_lines.len() as f32) * 13.5 + 10.0).max(min_box_h);
            let total_h = (label_lines.len() as f32) * 12.0 + box_h + 10.0;
            ensure(total_h.min(500.0), pages_ops, cursor_y);

            for line in &label_lines {
                let ops = pages_ops.last_mut().unwrap();
                let esc = encode_winansi_pdf_literal(line);
                ops.push_str(&format!(
                    "BT /F2 9 Tf 0.25 0.29 0.36 rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                    margin_x,
                    *cursor_y - 9.0
                ));
                *cursor_y -= 12.0;
            }
            *cursor_y -= 2.0;

            let ops = pages_ops.last_mut().unwrap();
            let box_y = *cursor_y - box_h;

            if field.comb && field.max_len.unwrap_or(0) > 0 && field.max_len.unwrap_or(0) <= 32 {
                let cells = field.max_len.unwrap() as usize;
                let cell_w = (content_w / (cells as f32)).min(24.0);
                let total_comb_w = cell_w * (cells as f32);
                ops.push_str(&format!(
                    "q 0.99 0.99 1.00 rg 0.65 0.70 0.76 RG 0.7 w {:.2} {:.2} {:.2} {:.2} re B ",
                    margin_x, box_y, total_comb_w, box_h
                ));
                for c in 1..cells {
                    let x = margin_x + (c as f32) * cell_w;
                    ops.push_str(&format!(
                        "{:.2} {:.2} m {:.2} {:.2} l S ",
                        x,
                        box_y,
                        x,
                        box_y + box_h
                    ));
                }
                ops.push_str("Q\n");
                for (c, ch) in display_val.chars().take(cells).enumerate() {
                    let s = ch.to_string();
                    let esc = encode_winansi_pdf_literal(&s);
                    let x = margin_x + (c as f32) * cell_w + (cell_w - 6.0) * 0.5;
                    ops.push_str(&format!(
                        "BT /F3 10.5 Tf 0.10 0.12 0.16 rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                        x,
                        box_y + (box_h - 10.0) * 0.5 + 1.5
                    ));
                }
            } else {
                ops.push_str(&format!(
                    "q 0.99 0.99 1.00 rg 0.68 0.73 0.79 RG 0.7 w {:.2} {:.2} {:.2} {:.2} re B Q\n",
                    margin_x, box_y, content_w, box_h
                ));
                let text_color = if field.field_type == FormFieldType::Signature {
                    "0.48 0.52 0.58"
                } else {
                    "0.10 0.12 0.16"
                };
                let mut text_y = if value_lines.len() == 1 && !field.multiline {
                    box_y + (box_h - 10.0) * 0.5 + 2.0
                } else {
                    box_y + box_h - 14.0
                };
                for line in &value_lines {
                    if !line.is_empty() {
                        let esc = encode_winansi_pdf_literal(line);
                        let tw = estimate_text_width(line, 10.0, is_mono);
                        let tx = match field.alignment {
                            TextFieldAlign::Left => margin_x + 7.0,
                            TextFieldAlign::Center => {
                                margin_x + ((content_w - tw) * 0.5).max(7.0)
                            }
                            TextFieldAlign::Right => {
                                margin_x + (content_w - 7.0 - tw).max(7.0)
                            }
                        };
                        ops.push_str(&format!(
                            "BT {value_font} 10 Tf {text_color} rg 1 0 0 1 {:.2} {:.2} Tm ({esc}) Tj ET\n",
                            tx, text_y
                        ));
                    }
                    text_y -= 13.5;
                }
            }

            *cursor_y = box_y - 10.0;
        }
    }
}

fn build_standard_pdf_from_page_streams(
    pages_ops: Vec<String>,
    page_w: f32,
    page_h: f32,
) -> Result<Vec<u8>, PdfError> {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();

    let f1_id = doc.add_object(make_type1_font_dict("Helvetica", true));
    let f2_id = doc.add_object(make_type1_font_dict("Helvetica-Bold", true));
    let f3_id = doc.add_object(make_type1_font_dict("Courier", true));
    let f4_id = doc.add_object(make_type1_font_dict("ZapfDingbats", false));

    let mut font_res = Dictionary::new();
    font_res.set("F1", Object::Reference(f1_id));
    font_res.set("F2", Object::Reference(f2_id));
    font_res.set("F3", Object::Reference(f3_id));
    font_res.set("F4", Object::Reference(f4_id));

    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(font_res));
    let resources_id = doc.add_object(Object::Dictionary(resources));

    let mut kids: Vec<Object> = Vec::with_capacity(pages_ops.len());
    for ops in pages_ops {
        let bytes = ops.into_bytes();
        let mut sdict = Dictionary::new();
        sdict.set("Length", Object::Integer(bytes.len() as i64));
        let content_id = doc.add_object(Object::Stream(Stream::new(sdict, bytes)));

        let mut page_dict = Dictionary::new();
        page_dict.set("Type", Object::Name(b"Page".to_vec()));
        page_dict.set("Parent", Object::Reference(pages_id));
        page_dict.set(
            "MediaBox",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Real(page_w),
                Object::Real(page_h),
            ]),
        );
        page_dict.set("Resources", Object::Reference(resources_id));
        page_dict.set("Contents", Object::Reference(content_id));
        let page_id = doc.add_object(Object::Dictionary(page_dict));
        kids.push(Object::Reference(page_id));
    }

    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set("Count", Object::Integer(kids.len() as i64));
    pages_dict.set("Kids", Object::Array(kids));
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    let catalog_id = doc.add_object(Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| PdfError::FormUpdate(format!("failed to serialize flattened XFA PDF: {e}")))?;
    Ok(out)
}

fn make_type1_font_dict(base_font: &str, win_ansi: bool) -> Object {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"Font".to_vec()));
    dict.set("Subtype", Object::Name(b"Type1".to_vec()));
    dict.set("BaseFont", Object::Name(base_font.as_bytes().to_vec()));
    if win_ansi {
        dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    }
    Object::Dictionary(dict)
}
