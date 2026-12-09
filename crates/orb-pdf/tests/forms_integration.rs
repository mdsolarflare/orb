use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
use lopdf::{
    Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream,
    StringFormat,
};
use orb_pdf::{
    FormChoiceOption, FormFieldType, FormFieldUpdate, FormFieldValue, PdfError, PdfExportMode,
    PdfOverlay, PdfOverlayColor, PdfOverlayFont, PdfOverlayKind, TextFieldAlign, WebTrustProvider,
    apply_form_updates, export_pdf_edits, export_pdf_with_mode, flatten_form_pdf, inspect_pdf,
};

/// Builds a rich multi-page PDF exercising real-world AcroForm constructs:
/// - Indirect `/Rect`, `/T`, `/Opt`
/// - Comb text field (`MaxLen = 9`, `Ff = 1 << 24`)
/// - Right-aligned currency field (`/Q 2`, `/DA (/Cour 10 Tf 0 0 0.5 rg)`)
/// - Multiline wrapped text field
/// - Dropdown with `[exportVal, displayVal]` pairs
/// - Editable combobox (`Ff = (1 << 17) | (1 << 18)`)
/// - Multi-select listbox (`Ff = 1 << 21`)
/// - Mutually-exclusive checkbox group with pre-existing non-empty custom `/AP /N` streams
/// - Deselectable radio group (`no_toggle_to_off == false`)
/// - Shared-name mirrored text field across Page 1 and Page 2
/// - Hidden widget (`/F 2`)
/// - Orphan widget in page `/Annots` not linked from `/AcroForm /Fields`
/// - Non-widget `/Link` annotation (must survive flattening)
/// - Custom font in `/AcroForm /DR /Font` (must survive incremental updates)
fn build_complex_form_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");

    let pages_id = doc.new_object_id();
    let page1_id = doc.new_object_id();
    let page2_id = doc.new_object_id();

    let helv_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Font".to_vec())),
        ("Subtype", Object::Name(b"Type1".to_vec())),
        ("BaseFont", Object::Name(b"Helvetica".to_vec())),
        ("Encoding", Object::Name(b"WinAnsiEncoding".to_vec())),
    ]));
    let custom_font_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Font".to_vec())),
        ("Subtype", Object::Name(b"Type1".to_vec())),
        ("BaseFont", Object::Name(b"Courier".to_vec())),
        ("Encoding", Object::Name(b"WinAnsiEncoding".to_vec())),
    ]));

    // 1. Comb SSN field with indirect /Rect and /T and tooltip /TU + required flag
    let comb_rect_id = doc.add_object(Object::Array(vec![
        Object::Integer(50),
        Object::Integer(700),
        Object::Integer(230),
        Object::Integer(722),
    ]));
    let comb_t_id = doc.add_object(Object::String(
        b"TaxIdComb".to_vec(),
        lopdf::StringFormat::Literal,
    ));
    let comb_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Tx".to_vec())),
        ("T", Object::Reference(comb_t_id)),
        (
            "TU",
            Object::String(
                b"Taxpayer Identification Number".to_vec(),
                lopdf::StringFormat::Literal,
            ),
        ),
        ("Ff", Object::Integer((1 << 24) | 2)), // Comb + Required
        ("MaxLen", Object::Integer(9)),
        ("V", Object::String(b"123456789".to_vec(), lopdf::StringFormat::Literal)),
        ("Rect", Object::Reference(comb_rect_id)),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));

    // 2. Right-aligned currency field with explicit /DA and /Q 2
    let amount_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Tx".to_vec())),
        ("T", Object::String(b"TotalAmount".to_vec(), lopdf::StringFormat::Literal)),
        ("Q", Object::Integer(2)),
        (
            "DA",
            Object::String(
                b"/Cour 10 Tf 0 0 0.5 rg".to_vec(),
                lopdf::StringFormat::Literal,
            ),
        ),
        ("DV", Object::String(b"0.00".to_vec(), lopdf::StringFormat::Literal)),
        ("Rect", Object::Array(vec![50.into(), 660.into(), 200.into(), 682.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));

    // 3. Multiline paragraph field
    let bio_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Tx".to_vec())),
        ("T", Object::String(b"Comments".to_vec(), lopdf::StringFormat::Literal)),
        ("Ff", Object::Integer(1 << 12)), // Multiline
        ("Rect", Object::Array(vec![50.into(), 560.into(), 210.into(), 640.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));

    // 4. Dropdown with [exportVal, displayVal] pairs in indirect /Opt
    let state_opt_id = doc.add_object(Object::Array(vec![
        Object::Array(vec![
            Object::String(b"CA".to_vec(), lopdf::StringFormat::Literal),
            Object::String(b"California".to_vec(), lopdf::StringFormat::Literal),
        ]),
        Object::Array(vec![
            Object::String(b"NY".to_vec(), lopdf::StringFormat::Literal),
            Object::String(b"New York".to_vec(), lopdf::StringFormat::Literal),
        ]),
        Object::Array(vec![
            Object::String(b"TX".to_vec(), lopdf::StringFormat::Literal),
            Object::String(b"Texas".to_vec(), lopdf::StringFormat::Literal),
        ]),
    ]));
    let state_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Ch".to_vec())),
        ("Ff", Object::Integer(1 << 17)), // Combo
        ("T", Object::String(b"State".to_vec(), lopdf::StringFormat::Literal)),
        ("Opt", Object::Reference(state_opt_id)),
        ("V", Object::String(b"CA".to_vec(), lopdf::StringFormat::Literal)),
        ("Rect", Object::Array(vec![50.into(), 520.into(), 230.into(), 542.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));

    // 5. Editable ComboBox
    let editable_combo_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Ch".to_vec())),
        ("Ff", Object::Integer((1 << 17) | (1 << 18))), // Combo + Edit
        ("T", Object::String(b"RoleTitle".to_vec(), lopdf::StringFormat::Literal)),
        (
            "Opt",
            Object::Array(vec![
                Object::String(b"Engineer".to_vec(), lopdf::StringFormat::Literal),
                Object::String(b"Designer".to_vec(), lopdf::StringFormat::Literal),
            ]),
        ),
        ("Rect", Object::Array(vec![260.into(), 520.into(), 440.into(), 542.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));

    // 6. Multi-select Listbox
    let tags_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Ch".to_vec())),
        ("Ff", Object::Integer(1 << 21)), // MultiSelect Listbox
        ("T", Object::String(b"Categories".to_vec(), lopdf::StringFormat::Literal)),
        (
            "Opt",
            Object::Array(vec![
                Object::String(b"Alpha".to_vec(), lopdf::StringFormat::Literal),
                Object::String(b"Beta".to_vec(), lopdf::StringFormat::Literal),
                Object::String(b"Gamma".to_vec(), lopdf::StringFormat::Literal),
            ]),
        ),
        (
            "V",
            Object::Array(vec![Object::String(
                b"Beta".to_vec(),
                lopdf::StringFormat::Literal,
            )]),
        ),
        ("Rect", Object::Array(vec![260.into(), 560.into(), 440.into(), 640.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));

    // 7. Mutually-exclusive Checkbox group with REAL custom non-empty /AP /N streams
    let custom_ap_single = doc.add_object(Object::Stream(Stream::new(
        Dictionary::from_iter(vec![
            ("Type", Object::Name(b"XObject".to_vec())),
            ("Subtype", Object::Name(b"Form".to_vec())),
            ("BBox", Object::Array(vec![0.into(), 0.into(), 14.into(), 14.into()])),
        ]),
        b"q 0 0 0 RG 1 w 2 2 m 12 12 l 2 12 m 12 2 l S Q\n".to_vec(),
    )));
    let custom_ap_married = doc.add_object(Object::Stream(Stream::new(
        Dictionary::from_iter(vec![
            ("Type", Object::Name(b"XObject".to_vec())),
            ("Subtype", Object::Name(b"Form".to_vec())),
            ("BBox", Object::Array(vec![0.into(), 0.into(), 14.into(), 14.into()])),
        ]),
        b"q 0 0 0 RG 1 w 2 2 m 12 12 l 2 12 m 12 2 l S Q\n".to_vec(),
    )));
    let custom_ap_off = doc.add_object(Object::Stream(Stream::new(
        Dictionary::from_iter(vec![
            ("Type", Object::Name(b"XObject".to_vec())),
            ("Subtype", Object::Name(b"Form".to_vec())),
            ("BBox", Object::Array(vec![0.into(), 0.into(), 14.into(), 14.into()])),
        ]),
        b"q Q\n".to_vec(),
    )));

    let cb_group_parent_id = doc.new_object_id();
    let cb_kid_single_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("Parent", Object::Reference(cb_group_parent_id)),
        ("AS", Object::Name(b"Single".to_vec())),
        (
            "AP",
            Object::Dictionary(Dictionary::from_iter(vec![(
                "N",
                Object::Dictionary(Dictionary::from_iter(vec![
                    ("Single", Object::Reference(custom_ap_single)),
                    ("Off", Object::Reference(custom_ap_off)),
                ])),
            )])),
        ),
        ("Rect", Object::Array(vec![50.into(), 480.into(), 64.into(), 494.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));
    let cb_kid_married_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("Parent", Object::Reference(cb_group_parent_id)),
        ("AS", Object::Name(b"Off".to_vec())),
        (
            "AP",
            Object::Dictionary(Dictionary::from_iter(vec![(
                "N",
                Object::Dictionary(Dictionary::from_iter(vec![
                    ("Married", Object::Reference(custom_ap_married)),
                    ("Off", Object::Reference(custom_ap_off)),
                ])),
            )])),
        ),
        ("Rect", Object::Array(vec![120.into(), 480.into(), 134.into(), 494.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));
    doc.objects.insert(
        cb_group_parent_id,
        Object::Dictionary(Dictionary::from_iter(vec![
            ("FT", Object::Name(b"Btn".to_vec())),
            ("T", Object::String(b"FilingStatus".to_vec(), lopdf::StringFormat::Literal)),
            ("V", Object::Name(b"Single".to_vec())),
            (
                "Kids",
                Object::Array(vec![
                    Object::Reference(cb_kid_single_id),
                    Object::Reference(cb_kid_married_id),
                ]),
            ),
        ])),
    );

    // 8. Deselectable Radio group (Ff = 1 << 15 only, no_toggle_to_off = false)
    let radio_parent_id = doc.new_object_id();
    let radio_k1 = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("Parent", Object::Reference(radio_parent_id)),
        ("AS", Object::Name(b"Yes".to_vec())),
        ("Rect", Object::Array(vec![50.into(), 440.into(), 64.into(), 454.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));
    let radio_k2 = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("Parent", Object::Reference(radio_parent_id)),
        ("AS", Object::Name(b"Off".to_vec())),
        ("Rect", Object::Array(vec![120.into(), 440.into(), 134.into(), 454.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));
    doc.objects.insert(
        radio_parent_id,
        Object::Dictionary(Dictionary::from_iter(vec![
            ("FT", Object::Name(b"Btn".to_vec())),
            ("Ff", Object::Integer(1 << 15)), // Radio, toggleable to Off
            ("T", Object::String(b"OptIn".to_vec(), lopdf::StringFormat::Literal)),
            ("V", Object::Name(b"Yes".to_vec())),
            (
                "Opt",
                Object::Array(vec![
                    Object::String(b"Yes".to_vec(), lopdf::StringFormat::Literal),
                    Object::String(b"No".to_vec(), lopdf::StringFormat::Literal),
                ]),
            ),
            (
                "Kids",
                Object::Array(vec![Object::Reference(radio_k1), Object::Reference(radio_k2)]),
            ),
        ])),
    );

    // 9. Shared-name mirrored text field across Page 1 and Page 2
    let mirror_parent_id = doc.new_object_id();
    let mirror_w1 = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("Parent", Object::Reference(mirror_parent_id)),
        ("Rect", Object::Array(vec![50.into(), 400.into(), 230.into(), 422.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(4)),
    ]));
    let mirror_w2 = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("Parent", Object::Reference(mirror_parent_id)),
        ("Rect", Object::Array(vec![50.into(), 700.into(), 230.into(), 722.into()])),
        ("P", Object::Reference(page2_id)),
        ("F", Object::Integer(4)),
    ]));
    doc.objects.insert(
        mirror_parent_id,
        Object::Dictionary(Dictionary::from_iter(vec![
            ("FT", Object::Name(b"Tx".to_vec())),
            ("T", Object::String(b"MirroredName".to_vec(), lopdf::StringFormat::Literal)),
            ("V", Object::String(b"Initial".to_vec(), lopdf::StringFormat::Literal)),
            (
                "Kids",
                Object::Array(vec![Object::Reference(mirror_w1), Object::Reference(mirror_w2)]),
            ),
        ])),
    );

    // 10. Hidden widget (/F 2 = Hidden)
    let hidden_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Tx".to_vec())),
        ("T", Object::String(b"InternalCalc".to_vec(), lopdf::StringFormat::Literal)),
        ("Rect", Object::Array(vec![50.into(), 360.into(), 120.into(), 380.into()])),
        ("P", Object::Reference(page1_id)),
        ("F", Object::Integer(2)), // Hidden!
    ]));

    // 11. Orphan widget NOT listed in /AcroForm /Fields (only in Page 2 /Annots)
    let orphan_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Widget".to_vec())),
        ("FT", Object::Name(b"Tx".to_vec())),
        ("T", Object::String(b"OrphanNote".to_vec(), lopdf::StringFormat::Literal)),
        ("V", Object::String(b"OrphanVal".to_vec(), lopdf::StringFormat::Literal)),
        ("Rect", Object::Array(vec![50.into(), 650.into(), 250.into(), 672.into()])),
        ("P", Object::Reference(page2_id)),
        ("F", Object::Integer(4)),
    ]));

    // 12. Non-widget Link annotation on Page 1 (must survive flattening!)
    let link_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Annot".to_vec())),
        ("Subtype", Object::Name(b"Link".to_vec())),
        ("Rect", Object::Array(vec![50.into(), 50.into(), 200.into(), 70.into()])),
        (
            "A",
            Object::Dictionary(Dictionary::from_iter(vec![
                ("S", Object::Name(b"URI".to_vec())),
                ("URI", Object::String(b"https://example.org".to_vec(), lopdf::StringFormat::Literal)),
            ])),
        ),
    ]));

    let p1_content = doc.add_object(Object::Stream(Stream::new(
        Dictionary::new(),
        b"q 0.5 0 0 0.5 0 0 cm BT /F1 12 Tf 50 760 Td (Page 1) Tj ET\n".to_vec(), // Intentionally unbalanced q/cm!
    )));
    let p2_content = doc.add_object(Object::Stream(Stream::new(
        Dictionary::new(),
        b"BT /F1 12 Tf 50 760 Td (Page 2) Tj ET\n".to_vec(),
    )));

    let resources = Object::Dictionary(Dictionary::from_iter(vec![(
        "Font",
        Object::Dictionary(Dictionary::from_iter(vec![("F1", Object::Reference(helv_id))])),
    )]));

    doc.objects.insert(
        page1_id,
        Object::Dictionary(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Page".to_vec())),
            ("Parent", Object::Reference(pages_id)),
            ("MediaBox", Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()])),
            ("Resources", resources.clone()),
            ("Contents", Object::Reference(p1_content)),
            (
                "Annots",
                Object::Array(vec![
                    Object::Reference(comb_id),
                    Object::Reference(amount_id),
                    Object::Reference(bio_id),
                    Object::Reference(state_id),
                    Object::Reference(editable_combo_id),
                    Object::Reference(tags_id),
                    Object::Reference(cb_kid_single_id),
                    Object::Reference(cb_kid_married_id),
                    Object::Reference(radio_k1),
                    Object::Reference(radio_k2),
                    Object::Reference(mirror_w1),
                    Object::Reference(hidden_id),
                    Object::Reference(link_id),
                ]),
            ),
        ])),
    );

    doc.objects.insert(
        page2_id,
        Object::Dictionary(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Page".to_vec())),
            ("Parent", Object::Reference(pages_id)),
            ("MediaBox", Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()])),
            ("Resources", resources),
            ("Contents", Object::Reference(p2_content)),
            (
                "Annots",
                Object::Array(vec![Object::Reference(mirror_w2), Object::Reference(orphan_id)]),
            ),
        ])),
    );

    doc.objects.insert(
        pages_id,
        Object::Dictionary(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Pages".to_vec())),
            (
                "Kids",
                Object::Array(vec![Object::Reference(page1_id), Object::Reference(page2_id)]),
            ),
            ("Count", Object::Integer(2)),
        ])),
    );

    let acroform_id = doc.add_object(Dictionary::from_iter(vec![
        (
            "Fields",
            Object::Array(vec![
                Object::Reference(comb_id),
                Object::Reference(amount_id),
                Object::Reference(bio_id),
                Object::Reference(state_id),
                Object::Reference(editable_combo_id),
                Object::Reference(tags_id),
                Object::Reference(cb_group_parent_id),
                Object::Reference(radio_parent_id),
                Object::Reference(mirror_parent_id),
                Object::Reference(hidden_id),
            ]),
        ),
        ("NeedAppearances", Object::Boolean(true)),
        (
            "DR",
            Object::Dictionary(Dictionary::from_iter(vec![(
                "Font",
                Object::Dictionary(Dictionary::from_iter(vec![(
                    "MyCustomFont",
                    Object::Reference(custom_font_id),
                )])),
            )])),
        ),
    ]));

    let catalog_id = doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Catalog".to_vec())),
        ("Pages", Object::Reference(pages_id)),
        ("AcroForm", Object::Reference(acroform_id)),
    ]));
    doc.trailer.set("Root", Object::Reference(catalog_id));
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::String(b"0123456789ABCDEF".to_vec(), lopdf::StringFormat::Hexadecimal),
            Object::String(b"0123456789ABCDEF".to_vec(), lopdf::StringFormat::Hexadecimal),
        ]),
    );

    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("save_to failed");
    bytes
}

#[test]
fn parses_and_updates_real_world_acroform_field_types_and_preserves_custom_ap_and_dr() {
    let raw = build_complex_form_pdf();
    let trust = WebTrustProvider::default();
    let inspected = inspect_pdf(&raw, Some("complex.pdf"), &trust).expect("inspect failed");

    assert!(inspected.has_forms);
    assert_eq!(inspected.page_count, 2);

    // Comb + indirect /Rect + /T + /TU + required
    let comb = inspected
        .form_fields
        .iter()
        .find(|f| f.name == "TaxIdComb")
        .expect("TaxIdComb missing");
    assert!(comb.comb);
    assert!(comb.required);
    assert_eq!(comb.max_len, Some(9));
    assert_eq!(
        comb.tooltip.as_deref(),
        Some("Taxpayer Identification Number")
    );
    assert_eq!(comb.value, FormFieldValue::Text("123456789".into()));

    // Right-aligned field with /DA and /DV fallback
    let amount = inspected
        .form_fields
        .iter()
        .find(|f| f.name == "TotalAmount")
        .expect("TotalAmount missing");
    assert_eq!(amount.alignment, TextFieldAlign::Right);
    assert_eq!(amount.font_size, Some(10.0));
    assert_eq!(amount.value, FormFieldValue::Text("0.00".into()));
    assert_eq!(amount.default_value, FormFieldValue::Text("0.00".into()));

    // Dropdown [exportVal, displayVal]
    let state = inspected
        .form_fields
        .iter()
        .find(|f| f.name == "State")
        .expect("State missing");
    assert_eq!(state.field_type, FormFieldType::Dropdown);
    assert_eq!(
        state.choice_options,
        vec![
            FormChoiceOption {
                export_value: "CA".into(),
                label: "California".into(),
            },
            FormChoiceOption {
                export_value: "NY".into(),
                label: "New York".into(),
            },
            FormChoiceOption {
                export_value: "TX".into(),
                label: "Texas".into(),
            },
        ]
    );
    assert_eq!(state.value, FormFieldValue::Choice("CA".into()));

    // Editable combobox
    let role = inspected
        .form_fields
        .iter()
        .find(|f| f.name == "RoleTitle")
        .expect("RoleTitle missing");
    assert_eq!(role.field_type, FormFieldType::Dropdown);
    assert!(role.editable);

    // Multi-select listbox
    let tags = inspected
        .form_fields
        .iter()
        .find(|f| f.name == "Categories")
        .expect("Categories missing");
    assert_eq!(tags.field_type, FormFieldType::Listbox);
    assert!(tags.multi_select);
    assert_eq!(tags.value, FormFieldValue::MultiChoice(vec!["Beta".into()]));

    // Mutually-exclusive checkbox group
    let cb_widgets: Vec<_> = inspected
        .form_fields
        .iter()
        .filter(|f| f.name == "FilingStatus")
        .collect();
    assert_eq!(cb_widgets.len(), 2);
    assert!(cb_widgets.iter().all(|w| w.mutually_exclusive));
    assert_eq!(cb_widgets[0].value, FormFieldValue::Choice("Single".into()));

    // Deselectable radio group
    let radio_widgets: Vec<_> = inspected
        .form_fields
        .iter()
        .filter(|f| f.name == "OptIn")
        .collect();
    assert_eq!(radio_widgets.len(), 2);
    assert!(!radio_widgets[0].no_toggle_to_off);
    assert_eq!(radio_widgets[0].option_label.as_deref(), Some("Yes"));
    assert_eq!(radio_widgets[1].option_label.as_deref(), Some("No"));

    // Mirrored text field across pages 1 and 2
    let mirrored: Vec<_> = inspected
        .form_fields
        .iter()
        .filter(|f| f.name == "MirroredName")
        .collect();
    assert_eq!(mirrored.len(), 2);
    assert_eq!(mirrored[0].page_index, 0);
    assert_eq!(mirrored[1].page_index, 1);

    // Hidden widget detected
    let hidden = inspected
        .form_fields
        .iter()
        .find(|f| f.name == "InternalCalc")
        .expect("InternalCalc missing");
    assert!(hidden.hidden);

    // Orphan widget discovered via fallback page /Annots scan
    let orphan = inspected
        .form_fields
        .iter()
        .find(|f| f.name == "OrphanNote")
        .expect("OrphanNote missing");
    assert_eq!(orphan.page_index, 1);
    assert_eq!(orphan.value, FormFieldValue::Text("OrphanVal".into()));

    // Apply updates across all field types!
    let updates = vec![
        FormFieldUpdate {
            field_name: "TaxIdComb".into(),
            value: FormFieldValue::Text("987654321".into()),
        },
        FormFieldUpdate {
            field_name: "TotalAmount".into(),
            value: FormFieldValue::Text("1,250.50".into()),
        },
        FormFieldUpdate {
            field_name: "Comments".into(),
            value: FormFieldValue::Text(
                "This is a long multiline comment that should word-wrap neatly across multiple lines in the generated PDF appearance stream.".into(),
            ),
        },
        FormFieldUpdate {
            field_name: "State".into(),
            value: FormFieldValue::Choice("NY".into()),
        },
        FormFieldUpdate {
            field_name: "RoleTitle".into(),
            value: FormFieldValue::Choice("Principal Architect".into()),
        },
        FormFieldUpdate {
            field_name: "Categories".into(),
            value: FormFieldValue::MultiChoice(vec!["Alpha".into(), "Gamma".into()]),
        },
        FormFieldUpdate {
            field_name: "FilingStatus".into(),
            value: FormFieldValue::Choice("Married".into()),
        },
        FormFieldUpdate {
            field_name: "OptIn".into(),
            value: FormFieldValue::Choice("Off".into()),
        },
        FormFieldUpdate {
            field_name: "MirroredName".into(),
            value: FormFieldValue::Text("Ada Lovelace".into()),
        },
        FormFieldUpdate {
            field_name: "OrphanNote".into(),
            value: FormFieldValue::Text("Updated orphan".into()),
        },
    ];

    let updated = apply_form_updates(&raw, &updates).expect("apply_form_updates failed");
    assert!(updated.starts_with(&raw));

    let reloaded = inspect_pdf(&updated, Some("complex.filled.pdf"), &trust)
        .expect("re-inspect failed");

    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "TaxIdComb").unwrap().value,
        FormFieldValue::Text("987654321".into())
    );
    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "TotalAmount").unwrap().value,
        FormFieldValue::Text("1,250.50".into())
    );
    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "State").unwrap().value,
        FormFieldValue::Choice("NY".into())
    );
    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "RoleTitle").unwrap().value,
        FormFieldValue::Choice("Principal Architect".into())
    );
    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "Categories").unwrap().value,
        FormFieldValue::MultiChoice(vec!["Alpha".into(), "Gamma".into()])
    );
    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "FilingStatus").unwrap().value,
        FormFieldValue::Choice("Married".into())
    );
    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "OptIn").unwrap().value,
        FormFieldValue::Choice("Off".into())
    );
    assert_eq!(
        reloaded.form_fields.iter().find(|f| f.name == "OrphanNote").unwrap().value,
        FormFieldValue::Text("Updated orphan".into())
    );
    for w in reloaded.form_fields.iter().filter(|f| f.name == "MirroredName") {
        assert_eq!(w.value, FormFieldValue::Text("Ada Lovelace".into()));
    }

    // Verify low-level PDF details on the updated document
    let reloaded_doc = Document::load_mem(&updated).expect("lopdf load updated");

    // 1. Existing /AcroForm /DR /Font /MyCustomFont was PRESERVED (not overwritten!)
    let af_ref = reloaded_doc.catalog().unwrap().get(b"AcroForm").unwrap().as_reference().unwrap();
    let af_dict = reloaded_doc.get_dictionary(af_ref).unwrap();
    let dr_fonts = af_dict
        .get(b"DR")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(
        dr_fonts.has(b"MyCustomFont"),
        "existing /AcroForm /DR /Font entries must be preserved"
    );

    // 2. State dropdown /AP /N renders display label "New York" while /V stores export value "NY"
    let state_field = reloaded.form_fields.iter().find(|f| f.name == "State").unwrap();
    let state_dict = reloaded_doc.get_dictionary(state_field.object_id).unwrap();
    let state_ap_ref = state_dict
        .get(b"AP")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_reference()
        .unwrap();
    let state_ap_stream = reloaded_doc.get_object(state_ap_ref).unwrap().as_stream().unwrap();
    let state_ap_str = String::from_utf8_lossy(&state_ap_stream.content);
    assert!(
        state_ap_str.contains("(New York)"),
        "dropdown /AP should render display label, got: {state_ap_str}"
    );

    // 3. Multiline Comments field word-wrapped into multiple Tj commands
    let bio_field = reloaded.form_fields.iter().find(|f| f.name == "Comments").unwrap();
    let bio_ap_ref = reloaded_doc
        .get_dictionary(bio_field.object_id)
        .unwrap()
        .get(b"AP")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_reference()
        .unwrap();
    let bio_ap_str = String::from_utf8_lossy(
        &reloaded_doc.get_object(bio_ap_ref).unwrap().as_stream().unwrap().content,
    );
    assert!(
        bio_ap_str.matches(") Tj").count() >= 3,
        "multiline text should word-wrap into multiple lines, got: {bio_ap_str}"
    );

    // 4. Comb field rendered 9 individual character draws
    let comb_field = reloaded.form_fields.iter().find(|f| f.name == "TaxIdComb").unwrap();
    let comb_ap_ref = reloaded_doc
        .get_dictionary(comb_field.object_id)
        .unwrap()
        .get(b"AP")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_reference()
        .unwrap();
    let comb_ap_str = String::from_utf8_lossy(
        &reloaded_doc.get_object(comb_ap_ref).unwrap().as_stream().unwrap().content,
    );
    assert_eq!(comb_ap_str.matches(") Tj").count(), 9);

    // 5. Mutually-exclusive checkbox group PRESERVED original custom cross /AP /N stream!
    let married_widget = reloaded
        .form_fields
        .iter()
        .find(|f| f.name == "FilingStatus" && f.on_state.as_deref() == Some("Married"))
        .unwrap();
    let married_dict = reloaded_doc.get_dictionary(married_widget.object_id).unwrap();
    assert_eq!(
        married_dict.get(b"AS").unwrap().as_name().unwrap(),
        b"Married"
    );
    let married_ap_ref = married_dict
        .get(b"AP")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Married")
        .unwrap()
        .as_reference()
        .unwrap();
    let married_ap_content = String::from_utf8_lossy(
        &reloaded_doc.get_object(married_ap_ref).unwrap().as_stream().unwrap().content,
    );
    assert!(
        married_ap_content.contains("2 2 m 12 12 l"),
        "custom checkbox appearance stream must be preserved, got: {married_ap_content}"
    );
}

#[test]
fn unicode_and_winansi_text_roundtrips_via_utf16be_and_octal_escapes() {
    let raw = build_complex_form_pdf();
    let trust = WebTrustProvider::default();
    let unicode_val = "José García — €1,250 · 東京テスト";

    let updated = apply_form_updates(
        &raw,
        &[FormFieldUpdate {
            field_name: "MirroredName".into(),
            value: FormFieldValue::Text(unicode_val.into()),
        }],
    )
    .expect("unicode update failed");

    let reloaded = inspect_pdf(&updated, Some("unicode.pdf"), &trust).expect("reload unicode");
    let field = reloaded
        .form_fields
        .iter()
        .find(|f| f.name == "MirroredName")
        .unwrap();
    assert_eq!(field.value, FormFieldValue::Text(unicode_val.into()));

    // Verify /AP /N encoded WinAnsi Latin-1 characters (é = \351, í = \355, € = \200, — = \227)
    let doc = Document::load_mem(&updated).unwrap();
    let ap_ref = doc
        .get_dictionary(field.object_id)
        .unwrap()
        .get(b"AP")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_reference()
        .unwrap();
    let ap_str = String::from_utf8_lossy(&doc.get_object(ap_ref).unwrap().as_stream().unwrap().content);
    assert!(ap_str.contains("\\351"), "expected WinAnsi é (\\351) in {ap_str}");
    assert!(ap_str.contains("\\200"), "expected WinAnsi € (\\200) in {ap_str}");
    assert!(ap_str.contains("\\227"), "expected WinAnsi — (\\227) in {ap_str}");
}

#[test]
fn xref_stream_pdf_and_consecutive_incremental_updates_roundtrip() {
    let classic = build_complex_form_pdf();
    let mut doc = Document::load_mem(&classic).unwrap();
    let mut modern_bytes = Vec::new();
    doc.save_modern(&mut modern_bytes)
        .expect("save_modern XRef stream failed");

    let trust = WebTrustProvider::default();
    let initial = inspect_pdf(&modern_bytes, Some("modern.pdf"), &trust).expect("inspect modern");
    assert!(initial.has_forms);

    // First incremental update onto XRef-stream PDF
    let rev1 = apply_form_updates(
        &modern_bytes,
        &[FormFieldUpdate {
            field_name: "MirroredName".into(),
            value: FormFieldValue::Text("Revision 1".into()),
        }],
    )
    .expect("rev1 update failed");
    assert!(rev1.starts_with(&modern_bytes));
    let insp1 = inspect_pdf(&rev1, Some("rev1.pdf"), &trust).expect("inspect rev1");
    assert_eq!(
        insp1.form_fields.iter().find(|f| f.name == "MirroredName").unwrap().value,
        FormFieldValue::Text("Revision 1".into())
    );

    // Second consecutive incremental update onto rev1
    let rev2 = apply_form_updates(
        &rev1,
        &[
            FormFieldUpdate {
                field_name: "MirroredName".into(),
                value: FormFieldValue::Text("Revision 2".into()),
            },
            FormFieldUpdate {
                field_name: "State".into(),
                value: FormFieldValue::Choice("TX".into()),
            },
        ],
    )
    .expect("rev2 update failed");
    assert!(rev2.starts_with(&rev1));
    let insp2 = inspect_pdf(&rev2, Some("rev2.pdf"), &trust).expect("inspect rev2");
    assert_eq!(
        insp2.form_fields.iter().find(|f| f.name == "MirroredName").unwrap().value,
        FormFieldValue::Text("Revision 2".into())
    );
    assert_eq!(
        insp2.form_fields.iter().find(|f| f.name == "State").unwrap().value,
        FormFieldValue::Choice("TX".into())
    );
}

#[test]
fn owner_password_encrypted_pdf_unlocks_updates_incrementally_and_flattens() {
    let raw = build_complex_form_pdf();
    let mut doc = Document::load_mem(&raw).unwrap();

    let crypt_filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let enc_state = EncryptionState::try_from(EncryptionVersion::V4 {
        document: &doc,
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: "owner-secret-password",
        user_password: "",
        permissions: Permissions::PRINTABLE | Permissions::FILLABLE,
    })
    .expect("encryption state");
    doc.encrypt(&enc_state).expect("encrypt doc");

    let mut enc_bytes = Vec::new();
    doc.save_to(&mut enc_bytes).expect("save encrypted pdf");

    let trust = WebTrustProvider::default();
    let inspected = inspect_pdf(&enc_bytes, Some("restricted.pdf"), &trust)
        .expect("owner-encrypted PDF with empty user password must open");
    assert!(inspected.has_forms);
    assert!(
        inspected
            .diagnostics
            .iter()
            .any(|d| d.code == "PDF_OWNER_ENCRYPTED")
    );

    // Incremental update preserves encryption & original bytes and decrypts back cleanly
    let updated = apply_form_updates(
        &enc_bytes,
        &[FormFieldUpdate {
            field_name: "MirroredName".into(),
            value: FormFieldValue::Text("Encrypted Edit OK".into()),
        }],
    )
    .expect("incremental update on owner-encrypted PDF failed");
    assert!(updated.starts_with(&enc_bytes));

    let reloaded = inspect_pdf(&updated, Some("restricted.filled.pdf"), &trust)
        .expect("reload updated encrypted PDF");
    assert_eq!(
        reloaded
            .form_fields
            .iter()
            .find(|f| f.name == "MirroredName")
            .unwrap()
            .value,
        FormFieldValue::Text("Encrypted Edit OK".into())
    );

    // Flattened export on owner-encrypted PDF succeeds and removes interactive forms
    let flattened = flatten_form_pdf(
        &enc_bytes,
        &[FormFieldUpdate {
            field_name: "MirroredName".into(),
            value: FormFieldValue::Text("Flattened Encrypted".into()),
        }],
    )
    .expect("flatten owner-encrypted PDF failed");
    let flat_insp = inspect_pdf(&flattened, Some("restricted.flattened.pdf"), &trust)
        .expect("inspect flattened encrypted PDF");
    assert!(!flat_insp.has_forms);
    assert!(flat_insp.form_fields.is_empty());

    // Now verify that a PDF with a NON-EMPTY user password returns PdfError::Encrypted
    let mut locked_doc = Document::load_mem(&raw).unwrap();
    let crypt_filter2: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let locked_state = EncryptionState::try_from(EncryptionVersion::V4 {
        document: &locked_doc,
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter2)]),
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: "owner",
        user_password: "must-type-password",
        permissions: Permissions::PRINTABLE,
    })
    .expect("locked encryption state");
    locked_doc.encrypt(&locked_state).expect("encrypt locked");
    let mut locked_bytes = Vec::new();
    locked_doc.save_to(&mut locked_bytes).unwrap();

    let err = inspect_pdf(&locked_bytes, Some("locked.pdf"), &trust).unwrap_err();
    assert!(matches!(err, PdfError::Encrypted), "expected PdfError::Encrypted, got {err:?}");
}

#[test]
fn hybrid_xfa_reports_diagnostic_and_strips_stale_xfa_on_export() {
    let raw = build_complex_form_pdf();
    let mut doc = Document::load_mem(&raw).unwrap();
    let af_ref = doc
        .catalog()
        .unwrap()
        .get(b"AcroForm")
        .unwrap()
        .as_reference()
        .unwrap();
    let xfa_stream_id = doc.add_object(Object::Stream(Stream::new(
        Dictionary::new(),
        b"<xdp:xdp></xdp:xdp>".to_vec(),
    )));
    doc.get_dictionary_mut(af_ref)
        .unwrap()
        .set("XFA", Object::Reference(xfa_stream_id));
    let mut hybrid_bytes = Vec::new();
    doc.save_to(&mut hybrid_bytes).unwrap();

    let trust = WebTrustProvider::default();
    let insp = inspect_pdf(&hybrid_bytes, Some("hybrid.pdf"), &trust).unwrap();
    assert!(insp.has_forms);
    assert!(insp.diagnostics.iter().any(|d| d.code == "PDF_XFA_HYBRID"));

    let updated = apply_form_updates(
        &hybrid_bytes,
        &[FormFieldUpdate {
            field_name: "MirroredName".into(),
            value: FormFieldValue::Text("Clean AcroForm Value".into()),
        }],
    )
    .unwrap();
    let after = inspect_pdf(&updated, Some("hybrid.filled.pdf"), &trust).unwrap();
    assert!(
        !after.diagnostics.iter().any(|d| d.code == "PDF_XFA_HYBRID"),
        "stale /XFA entry should be stripped on update so Acrobat displays AcroForm edits"
    );
    assert_eq!(
        after
            .form_fields
            .iter()
            .find(|f| f.name == "MirroredName")
            .unwrap()
            .value,
        FormFieldValue::Text("Clean AcroForm Value".into())
    );
}

#[test]
fn flatten_form_pdf_bakes_edited_and_unedited_fields_and_preserves_links() {
    let raw = build_complex_form_pdf();
    let flattened = export_pdf_with_mode(
        &raw,
        &[
            FormFieldUpdate {
                field_name: "MirroredName".into(),
                value: FormFieldValue::Text("Katherine Johnson".into()),
            },
            FormFieldUpdate {
                field_name: "State".into(),
                value: FormFieldValue::Choice("TX".into()),
            },
        ],
        PdfExportMode::Flattened,
    )
    .expect("flatten failed");

    let trust = WebTrustProvider::default();
    let insp = inspect_pdf(&flattened, Some("flattened.pdf"), &trust).expect("inspect flattened");
    assert!(!insp.has_forms);
    assert!(insp.form_fields.is_empty());
    assert_eq!(insp.page_count, 2);

    let flat_doc = Document::load_mem(&flattened).unwrap();
    assert!(
        !flat_doc.catalog().unwrap().has(b"AcroForm"),
        "/AcroForm must be removed in flattened PDF"
    );

    let page_ids: Vec<_> = flat_doc.get_pages().into_values().collect();
    let page1_dict = flat_doc.get_dictionary(page_ids[0]).unwrap();

    // Non-widget /Link annotation on page 1 was preserved while all widgets were removed!
    let p1_annots = page1_dict.get(b"Annots").unwrap().as_array().unwrap();
    assert_eq!(p1_annots.len(), 1);
    let kept_annot = flat_doc
        .get_dictionary(p1_annots[0].as_reference().unwrap())
        .unwrap();
    assert_eq!(kept_annot.get(b"Subtype").unwrap().as_name().unwrap(), b"Link");

    // Flattened XObjects exist in page 1 /Resources /XObject and bake BOTH edited and unedited fields
    let xobjs = page1_dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(!xobjs.is_empty(), "flattened XObjects must be attached to page /Resources");

    let mut all_xobj_text = String::new();
    for (_name, obj_ref) in xobjs.iter() {
        let oid = obj_ref.as_reference().unwrap();
        let stream = flat_doc.get_object(oid).unwrap().as_stream().unwrap();
        let decoded = stream
            .decompressed_content()
            .unwrap_or_else(|_| stream.content.clone());
        all_xobj_text.push_str(&String::from_utf8_lossy(&decoded));
        all_xobj_text.push('\n');
    }

    // Edited fields baked
    assert!(
        all_xobj_text.contains("(Katherine Johnson)"),
        "edited text field should be baked into flattened XObjects"
    );
    assert!(
        all_xobj_text.contains("(Texas)"),
        "edited dropdown label should be baked into flattened XObjects"
    );
    // Unedited pre-filled fields baked too! (TotalAmount = 0.00, TaxIdComb = 123456789)
    assert!(
        all_xobj_text.contains("(0.00)"),
        "unedited field value should be synthesized and baked into flattened XObjects"
    );
    assert!(
        all_xobj_text.contains("(1)") && all_xobj_text.contains("(9)"),
        "unedited comb field value should be baked into flattened XObjects"
    );

    // Page 1 content stream wraps original unbalanced content in q ... Q before Do calls
    let contents_arr = page1_dict.get(b"Contents").unwrap().as_array().unwrap();
    assert!(contents_arr.len() >= 3);
    let first_stream = flat_doc
        .get_object(contents_arr[0].as_reference().unwrap())
        .unwrap()
        .as_stream()
        .unwrap();
    assert_eq!(first_stream.content, b"q\n");
    let last_stream = flat_doc
        .get_object(contents_arr.last().unwrap().as_reference().unwrap())
        .unwrap()
        .as_stream()
        .unwrap();
    let last_str = String::from_utf8_lossy(&last_stream.content);
    assert!(last_str.starts_with("Q\n"));
    assert!(last_str.contains("/OrbFlat0 Do"));
}

#[test]
fn acroform_parsing_handles_upward_parent_inline_dicts_inferred_ft_v_checkbox_and_radio_opt() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();

    let mut page = Dictionary::new();
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set("Parent", Object::Reference(pages_id));
    page.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ]),
    );
    let page_id = doc.add_object(Object::Dictionary(page));

    // 1. Child widget referenced DIRECTLY in /AcroForm /Fields (parent omitted from /Fields!)
    let parent_id = doc.new_object_id();
    let child_widget_id = doc.new_object_id();
    let mut parent_dict = Dictionary::new();
    parent_dict.set("T", Object::String(b"ParentGroup".to_vec(), StringFormat::Literal));
    parent_dict.set("FT", Object::Name(b"Tx".to_vec()));
    parent_dict.set(
        "V",
        Object::String(b"Inherited Value".to_vec(), StringFormat::Literal),
    );
    parent_dict.set("TU", Object::String(b"Inherited Tooltip".to_vec(), StringFormat::Literal));
    parent_dict.set("Kids", Object::Array(vec![Object::Reference(child_widget_id)]));
    doc.objects
        .insert(parent_id, Object::Dictionary(parent_dict));

    let mut child_widget = Dictionary::new();
    child_widget.set("Type", Object::Name(b"Annot".to_vec()));
    child_widget.set("Subtype", Object::Name(b"Widget".to_vec()));
    child_widget.set("Parent", Object::Reference(parent_id));
    child_widget.set("P", Object::Reference(page_id));
    child_widget.set(
        "Rect",
        Object::Array(vec![
            Object::Integer(50),
            Object::Integer(700),
            Object::Integer(250),
            Object::Integer(722),
        ]),
    );
    doc.objects
        .insert(child_widget_id, Object::Dictionary(child_widget));

    // 2. Inline grouping node in /AcroForm /Fields pointing to indirect child widget
    let mut inline_child = Dictionary::new();
    inline_child.set("Type", Object::Name(b"Annot".to_vec()));
    inline_child.set("Subtype", Object::Name(b"Widget".to_vec()));
    inline_child.set("T", Object::String(b"City".to_vec(), StringFormat::Literal));
    inline_child.set("V", Object::String(b"Boston".to_vec(), StringFormat::Literal));
    inline_child.set("P", Object::Reference(page_id));
    inline_child.set(
        "Rect",
        Object::Array(vec![
            Object::Integer(50),
            Object::Integer(660),
            Object::Integer(250),
            Object::Integer(682),
        ]),
    );
    let inline_child_id = doc.add_object(Object::Dictionary(inline_child));

    let mut inline_group = Dictionary::new();
    inline_group.set("T", Object::String(b"Address".to_vec(), StringFormat::Literal));
    inline_group.set("FT", Object::Name(b"Tx".to_vec()));
    inline_group.set("Kids", Object::Array(vec![Object::Reference(inline_child_id)]));

    // 3. Widget missing /FT entirely, inferred from /Opt (Dropdown) and /DA (Text)
    let mut inferred_dropdown = Dictionary::new();
    inferred_dropdown.set("Type", Object::Name(b"Annot".to_vec()));
    inferred_dropdown.set("Subtype", Object::Name(b"Widget".to_vec()));
    inferred_dropdown.set("T", Object::String(b"InferredSelect".to_vec(), StringFormat::Literal));
    inferred_dropdown.set(
        "Opt",
        Object::Array(vec![
            Object::String(b"Low".to_vec(), StringFormat::Literal),
            Object::String(b"High".to_vec(), StringFormat::Literal),
        ]),
    );
    inferred_dropdown.set("V", Object::String(b"High".to_vec(), StringFormat::Literal));
    inferred_dropdown.set("P", Object::Reference(page_id));
    inferred_dropdown.set(
        "Rect",
        Object::Array(vec![
            Object::Integer(50),
            Object::Integer(620),
            Object::Integer(250),
            Object::Integer(642),
        ]),
    );
    let inferred_dropdown_id = doc.add_object(Object::Dictionary(inferred_dropdown));

    // 4. Backend-prefilled checkbox with /V /Yes while stale /AS is /Off
    let mut stale_as_cb = Dictionary::new();
    stale_as_cb.set("Type", Object::Name(b"Annot".to_vec()));
    stale_as_cb.set("Subtype", Object::Name(b"Widget".to_vec()));
    stale_as_cb.set("FT", Object::Name(b"Btn".to_vec()));
    stale_as_cb.set("T", Object::String(b"BackendChecked".to_vec(), StringFormat::Literal));
    stale_as_cb.set("V", Object::Name(b"Yes".to_vec()));
    stale_as_cb.set("AS", Object::Name(b"Off".to_vec()));
    stale_as_cb.set("P", Object::Reference(page_id));
    stale_as_cb.set(
        "Rect",
        Object::Array(vec![
            Object::Integer(50),
            Object::Integer(580),
            Object::Integer(66),
            Object::Integer(596),
        ]),
    );
    let stale_as_cb_id = doc.add_object(Object::Dictionary(stale_as_cb));

    // 5. Radio group where both kids share /AP /N /Yes and disambiguate via parent /Opt
    let radio_parent_id = doc.new_object_id();
    let radio_k1_id = doc.new_object_id();
    let radio_k2_id = doc.new_object_id();

    let mut dummy_ap_stream_dict = Dictionary::new();
    dummy_ap_stream_dict.set("Type", Object::Name(b"XObject".to_vec()));
    dummy_ap_stream_dict.set("Subtype", Object::Name(b"Form".to_vec()));
    dummy_ap_stream_dict.set(
        "BBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(14),
            Object::Integer(14),
        ]),
    );
    let dummy_ap_bytes = b"0 0 14 14 re S\n".to_vec();
    dummy_ap_stream_dict.set("Length", Object::Integer(dummy_ap_bytes.len() as i64));
    let shared_on_ap_id = doc.add_object(Object::Stream(Stream::new(
        dummy_ap_stream_dict,
        dummy_ap_bytes,
    )));

    let make_radio_kid = |x: i64, selected: bool| {
        let mut n = Dictionary::new();
        n.set("Yes", Object::Reference(shared_on_ap_id));
        let mut ap = Dictionary::new();
        ap.set("N", Object::Dictionary(n));
        let mut kid = Dictionary::new();
        kid.set("Type", Object::Name(b"Annot".to_vec()));
        kid.set("Subtype", Object::Name(b"Widget".to_vec()));
        kid.set("Parent", Object::Reference(radio_parent_id));
        kid.set("P", Object::Reference(page_id));
        kid.set(
            "AS",
            Object::Name(if selected { b"Yes".to_vec() } else { b"Off".to_vec() }),
        );
        kid.set("AP", Object::Dictionary(ap));
        kid.set(
            "Rect",
            Object::Array(vec![
                Object::Integer(x),
                Object::Integer(540),
                Object::Integer(x + 14),
                Object::Integer(554),
            ]),
        );
        kid
    };

    doc.objects
        .insert(radio_k1_id, Object::Dictionary(make_radio_kid(50, false)));
    doc.objects
        .insert(radio_k2_id, Object::Dictionary(make_radio_kid(90, true)));

    let mut radio_parent = Dictionary::new();
    radio_parent.set("FT", Object::Name(b"Btn".to_vec()));
    radio_parent.set("Ff", Object::Integer(1 << 15)); // Radio flag
    radio_parent.set("T", Object::String(b"DuplicateApRadio".to_vec(), StringFormat::Literal));
    radio_parent.set(
        "Opt",
        Object::Array(vec![
            Object::String(b"OptA".to_vec(), StringFormat::Literal),
            Object::String(b"OptB".to_vec(), StringFormat::Literal),
        ]),
    );
    radio_parent.set("V", Object::Name(b"OptB".to_vec()));
    radio_parent.set(
        "Kids",
        Object::Array(vec![
            Object::Reference(radio_k1_id),
            Object::Reference(radio_k2_id),
        ]),
    );
    doc.objects
        .insert(radio_parent_id, Object::Dictionary(radio_parent));

    // Attach annots to page
    if let Ok(p) = doc.get_dictionary_mut(page_id) {
        p.set(
            "Annots",
            Object::Array(vec![
                Object::Reference(child_widget_id),
                Object::Reference(inline_child_id),
                Object::Reference(inferred_dropdown_id),
                Object::Reference(stale_as_cb_id),
                Object::Reference(radio_k1_id),
                Object::Reference(radio_k2_id),
            ]),
        );
    }

    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Count", Object::Integer(1));
    pages.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    doc.objects.insert(pages_id, Object::Dictionary(pages));

    let mut af = Dictionary::new();
    af.set(
        "Fields",
        Object::Array(vec![
            Object::Reference(child_widget_id), // directly references child, NOT parent!
            Object::Dictionary(inline_group),   // inline parent dict in /Fields!
            Object::Reference(inferred_dropdown_id),
            Object::Reference(stale_as_cb_id),
            Object::Reference(radio_parent_id),
        ]),
    );
    let af_id = doc.add_object(Object::Dictionary(af));

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    catalog.set("AcroForm", Object::Reference(af_id));
    let catalog_id = doc.add_object(Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));

    let mut raw = Vec::new();
    doc.save_to(&mut raw).unwrap();

    let trust = WebTrustProvider::default();
    let insp = inspect_pdf(&raw, Some("quirky-acroform.pdf"), &trust).expect("inspect failed");
    assert!(insp.has_forms);

    // 1. Upward /Parent inheritance resolved name, FT, value, tooltip, and parent_object_id!
    let inherited = insp
        .form_fields
        .iter()
        .find(|f| f.name == "ParentGroup")
        .expect("upward /Parent field should be discovered");
    assert_eq!(inherited.field_type, FormFieldType::Text);
    assert_eq!(inherited.value, FormFieldValue::Text("Inherited Value".into()));
    assert_eq!(inherited.tooltip.as_deref(), Some("Inherited Tooltip"));
    assert_eq!(inherited.parent_object_id, Some(parent_id));

    // 2. Inline dict parent in /Fields resolved hierarchical name Address.City!
    let city = insp
        .form_fields
        .iter()
        .find(|f| f.name == "Address.City")
        .expect("inline parent child should be discovered");
    assert_eq!(city.field_type, FormFieldType::Text);
    assert_eq!(city.value, FormFieldValue::Text("Boston".into()));

    // 3. Missing /FT inferred as Dropdown from /Opt!
    let inferred = insp
        .form_fields
        .iter()
        .find(|f| f.name == "InferredSelect")
        .expect("inferred dropdown should be discovered");
    assert_eq!(inferred.field_type, FormFieldType::Dropdown);
    assert_eq!(inferred.value, FormFieldValue::Choice("High".into()));

    // 4. Backend-prefilled checkbox read /V /Yes despite stale /AS /Off!
    let cb = insp
        .form_fields
        .iter()
        .find(|f| f.name == "BackendChecked")
        .expect("checkbox should be discovered");
    assert_eq!(cb.value, FormFieldValue::Bool(true));

    // 5. Duplicate /AP /N radio kids disambiguated via /Opt into OptA and OptB!
    let radio_kids: Vec<_> = insp
        .form_fields
        .iter()
        .filter(|f| f.name == "DuplicateApRadio")
        .collect();
    assert_eq!(radio_kids.len(), 2);
    let states: Vec<_> = radio_kids
        .iter()
        .filter_map(|f| f.on_state.as_deref())
        .collect();
    assert_eq!(states, vec!["OptA", "OptB"]);

    // Verify updating upward-parent field and disambiguated radio round-trips cleanly!
    let updated = apply_form_updates(
        &raw,
        &[
            FormFieldUpdate {
                field_name: "ParentGroup".into(),
                value: FormFieldValue::Text("Updated Parent".into()),
            },
            FormFieldUpdate {
                field_name: "DuplicateApRadio".into(),
                value: FormFieldValue::Choice("OptA".into()),
            },
        ],
    )
    .expect("update quirky acroform");
    let reloaded = inspect_pdf(&updated, Some("quirky.filled.pdf"), &trust).unwrap();
    assert_eq!(
        reloaded
            .form_fields
            .iter()
            .find(|f| f.name == "ParentGroup")
            .unwrap()
            .value,
        FormFieldValue::Text("Updated Parent".into())
    );
    assert_eq!(
        reloaded
            .form_fields
            .iter()
            .find(|f| f.name == "DuplicateApRadio")
            .unwrap()
            .value,
        FormFieldValue::Choice("OptA".into())
    );
}

#[test]
fn dynamic_xfa_array_packets_parse_update_incrementally_and_flatten_to_standard_pdf() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();

    let mut page = Dictionary::new();
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set("Parent", Object::Reference(pages_id));
    page.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ]),
    );
    let page_id = doc.add_object(Object::Dictionary(page));
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Count", Object::Integer(1));
    pages.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    doc.objects.insert(pages_id, Object::Dictionary(pages));

    let template_xml = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
  <subform name="RootForm">
    <desc><text name="title">Grant Application Form</text></desc>
    <subform layout="tb">
      <subform name="VisualWrapper">
        <bind match="none"/>
        <draw name="Banner">
          <font size="14pt" weight="bold"/>
          <value><text>Applicant Details</text></value>
        </draw>
        <draw name="Instructions">
          <value><exData contentType="text/html"><body><p>Fill out <b>all</b> fields carefully.</p></body></exData></value>
        </draw>
        <draw name="Rule"><value><line/></value></draw>
      </subform>
    </subform>
    <subform name="Applicant">
      <field name="FullName">
        <caption><value><text>Full Name:</text></value></caption>
        <validate nullTest="error"/>
        <ui><textEdit/></ui>
      </field>
      <field name="GrantCode">
        <caption><value><text>Grant Code</text></value></caption>
        <bind match="dataRef" ref="$record.Meta.Code"/>
        <ui><textEdit><comb numberOfCells="6"/></textEdit></ui>
      </field>
      <field name="HiddenSecret" presence="hidden">
        <ui><textEdit/></ui>
      </field>
      <field name="SubmitBtn">
        <ui><button/></ui>
      </field>
      <field name="Country">
        <caption><value><text>Country</text></value></caption>
        <ui><choiceList open="userControl"/></ui>
        <items><text>United States</text><text>Canada</text></items>
        <items save="1"><text>US</text><text>CA</text></items>
      </field>
      <field name="Topics">
        <caption><value><text>Research Topics</text></value></caption>
        <ui><choiceList open="multiSelect"/></ui>
        <items><text>Physics</text><text>Biology</text><text>Computing</text></items>
        <items save="1"><text>PHY</text><text>BIO</text><text>CS</text></items>
      </field>
      <field name="Agree">
        <caption><value><text>Agree to terms</text></value></caption>
        <ui><checkButton/></ui>
        <items><text>YES</text><text>NO</text></items>
      </field>
      <exclGroup name="FundingTrack">
        <caption><value><text>Funding Track</text></value></caption>
        <field name="SeedOpt">
          <caption><value><text>Seed Grant</text></value></caption>
          <ui><checkButton shape="round"/></ui>
          <items><text>SEED</text></items>
        </field>
        <field name="FullOpt">
          <caption><value><text>Full Grant</text></value></caption>
          <ui><checkButton shape="round"/></ui>
          <items><text>FULL</text></items>
        </field>
      </exclGroup>
    </subform>
    <subform name="LineItems">
      <subform name="Row">
        <occur min="1" max="-1"/>
        <field name="ItemDesc">
          <caption><value><text>Description</text></value></caption>
          <ui><textEdit/></ui>
        </field>
        <field name="Amount">
          <caption><value><text>Amount</text></value></caption>
          <ui><numericEdit/></ui>
        </field>
      </subform>
    </subform>
  </subform>
</template>"#;

    let datasets_xml = r#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/">
  <xfa:data>
    <RootForm>
      <Applicant>
        <FullName>Marie Curie</FullName>
        <Country>US</Country>
        <Topics><value>PHY</value></Topics>
        <Agree>NO</Agree>
        <FundingTrack>SEED</FundingTrack>
      </Applicant>
      <LineItems>
        <Row><ItemDesc>Spectrometer</ItemDesc><Amount>1200</Amount></Row>
        <Row><ItemDesc>Lab Glassware</ItemDesc><Amount>350</Amount></Row>
      </LineItems>
    </RootForm>
    <Meta>
      <Code>AB1234</Code>
      <Untouched>KeepMe</Untouched>
    </Meta>
  </xfa:data>
</xfa:datasets>"#;

    let add_stream = |doc: &mut Document, s: &str| {
        let bytes = s.as_bytes().to_vec();
        let mut d = Dictionary::new();
        d.set("Length", Object::Integer(bytes.len() as i64));
        doc.add_object(Object::Stream(Stream::new(d, bytes)))
    };

    let pre_id = add_stream(&mut doc, "<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">");
    let tmpl_id = add_stream(&mut doc, template_xml);
    let ds_id = add_stream(&mut doc, datasets_xml);
    let post_id = add_stream(&mut doc, "</xdp:xdp>");

    let mut af = Dictionary::new();
    af.set("Fields", Object::Array(vec![]));
    af.set(
        "XFA",
        Object::Array(vec![
            Object::String(b"preamble".to_vec(), StringFormat::Literal),
            Object::Reference(pre_id),
            Object::String(b"template".to_vec(), StringFormat::Literal),
            Object::Reference(tmpl_id),
            Object::String(b"datasets".to_vec(), StringFormat::Literal),
            Object::Reference(ds_id),
            Object::String(b"postamble".to_vec(), StringFormat::Literal),
            Object::Reference(post_id),
        ]),
    );
    let af_id = doc.add_object(Object::Dictionary(af));

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    catalog.set("AcroForm", Object::Reference(af_id));
    let catalog_id = doc.add_object(Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));

    let mut raw = Vec::new();
    doc.save_to(&mut raw).unwrap();

    let trust = WebTrustProvider::default();
    let insp = inspect_pdf(&raw, Some("grant-xfa.pdf"), &trust).expect("inspect xfa");
    assert!(insp.has_forms);
    assert!(insp.form_fields.is_empty());
    assert!(insp.diagnostics.iter().any(|d| d.code == "PDF_XFA_DYNAMIC"));
    assert_eq!(insp.title.as_deref(), Some("Grant Application Form"));

    let xfa = insp.xfa_form.as_ref().expect("xfa_form parsed");
    assert_eq!(xfa.kind, orb_pdf::XfaFormKind::Dynamic);
    assert_eq!(xfa.xfa_version.as_deref(), Some("3.3"));
    assert!(xfa.has_datasets);

    // Hidden fields and pushbuttons must be excluded
    assert!(!xfa.fields.iter().any(|f| f.name.contains("HiddenSecret")));
    assert!(!xfa.fields.iter().any(|f| f.name.contains("SubmitBtn")));

    // Check parsed values including explicit dataRef bind, repeating rows, dual <items>, radio exclGroup
    let find = |name: &str| xfa.fields.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("missing XFA field {name}"));
    assert_eq!(
        find("RootForm.Applicant.FullName").value,
        FormFieldValue::Text("Marie Curie".into())
    );
    assert_eq!(find("RootForm.Applicant.FullName").label, "Full Name");
    assert!(find("RootForm.Applicant.FullName").required);
    assert_eq!(
        find("Meta.Code").value,
        FormFieldValue::Text("AB1234".into())
    );
    assert!(find("Meta.Code").comb);
    assert_eq!(find("Meta.Code").max_len, Some(6));
    assert_eq!(
        find("RootForm.Applicant.Country").value,
        FormFieldValue::Choice("US".into())
    );
    assert_eq!(find("RootForm.Applicant.Country").choice_options.len(), 2);
    assert_eq!(
        find("RootForm.Applicant.Country").choice_options[1].label,
        "Canada"
    );
    assert_eq!(
        find("RootForm.Applicant.Country").choice_options[1].export_value,
        "CA"
    );
    assert_eq!(
        find("RootForm.Applicant.Topics").value,
        FormFieldValue::MultiChoice(vec!["PHY".into()])
    );
    assert_eq!(
        find("RootForm.Applicant.Agree").value,
        FormFieldValue::Bool(false)
    );
    assert_eq!(
        find("RootForm.Applicant.FundingTrack").value,
        FormFieldValue::Choice("SEED".into())
    );
    // Repeating subform Row[0] and Row[1]
    assert_eq!(
        find("RootForm.LineItems.Row[0].ItemDesc").value,
        FormFieldValue::Text("Spectrometer".into())
    );
    assert_eq!(
        find("RootForm.LineItems.Row[1].ItemDesc").value,
        FormFieldValue::Text("Lab Glassware".into())
    );
    assert_eq!(
        find("RootForm.LineItems.Row[1].Amount").value,
        FormFieldValue::Text("350".into())
    );

    // Apply edits and verify incremental update round-trip
    let updates = vec![
        FormFieldUpdate {
            field_name: "RootForm.Applicant.FullName".into(),
            value: FormFieldValue::Text("Rosalind Franklin".into()),
        },
        FormFieldUpdate {
            field_name: "Meta.Code".into(),
            value: FormFieldValue::Text("XY9999".into()),
        },
        FormFieldUpdate {
            field_name: "RootForm.Applicant.Country".into(),
            value: FormFieldValue::Choice("CA".into()),
        },
        FormFieldUpdate {
            field_name: "RootForm.Applicant.Topics".into(),
            value: FormFieldValue::MultiChoice(vec!["BIO".into(), "CS".into()]),
        },
        FormFieldUpdate {
            field_name: "RootForm.Applicant.Agree".into(),
            value: FormFieldValue::Bool(true),
        },
        FormFieldUpdate {
            field_name: "RootForm.Applicant.FundingTrack".into(),
            value: FormFieldValue::Choice("FULL".into()),
        },
        FormFieldUpdate {
            field_name: "RootForm.LineItems.Row[1].Amount".into(),
            value: FormFieldValue::Text("475.50".into()),
        },
    ];

    let updated = apply_form_updates(&raw, &updates).expect("xfa incremental update failed");
    assert!(
        updated.starts_with(&raw),
        "XFA editable export must be an incremental update preserving original bytes"
    );

    let reloaded = inspect_pdf(&updated, Some("grant.filled.pdf"), &trust).expect("re-inspect xfa");
    let xfa2 = reloaded.xfa_form.as_ref().expect("reloaded xfa");
    let find2 = |name: &str| xfa2.fields.iter().find(|f| f.name == name).unwrap();
    assert_eq!(
        find2("RootForm.Applicant.FullName").value,
        FormFieldValue::Text("Rosalind Franklin".into())
    );
    assert_eq!(find2("Meta.Code").value, FormFieldValue::Text("XY9999".into()));
    assert_eq!(
        find2("RootForm.Applicant.Country").value,
        FormFieldValue::Choice("CA".into())
    );
    assert_eq!(
        find2("RootForm.Applicant.Topics").value,
        FormFieldValue::MultiChoice(vec!["BIO".into(), "CS".into()])
    );
    assert_eq!(
        find2("RootForm.Applicant.Agree").value,
        FormFieldValue::Bool(true)
    );
    assert_eq!(
        find2("RootForm.Applicant.FundingTrack").value,
        FormFieldValue::Choice("FULL".into())
    );
    assert_eq!(
        find2("RootForm.LineItems.Row[1].Amount").value,
        FormFieldValue::Text("475.50".into())
    );
    // Verify untouched XML node <Untouched>KeepMe</Untouched> was preserved in datasets
    let updated_str = String::from_utf8_lossy(&updated);
    assert!(
        updated_str.contains("<Untouched>KeepMe</Untouched>"),
        "untouched datasets XML elements must be preserved"
    );

    // Now flatten Dynamic XFA form into a standalone standard PDF!
    let flattened =
        export_pdf_with_mode(&raw, &updates, PdfExportMode::Flattened).expect("flatten xfa");
    let flat_insp = inspect_pdf(&flattened, Some("grant.flattened.pdf"), &trust)
        .expect("inspect flattened xfa");
    assert!(!flat_insp.has_forms);
    assert!(flat_insp.xfa_form.is_none());
    assert!(flat_insp.form_fields.is_empty());
    assert!(flat_insp.page_count >= 1);

    let flat_doc = Document::load_mem(&flattened).unwrap();
    assert!(!flat_doc.catalog().unwrap().has(b"AcroForm"));
    let mut rendered_ops = String::new();
    for (_num, pid) in flat_doc.get_pages() {
        let pdict = flat_doc.get_dictionary(pid).unwrap();
        let cid = pdict.get(b"Contents").unwrap().as_reference().unwrap();
        let cstream = flat_doc.get_object(cid).unwrap().as_stream().unwrap();
        rendered_ops.push_str(&String::from_utf8_lossy(&cstream.content));
    }
    assert!(rendered_ops.contains("(Grant Application Form)"));
    assert!(rendered_ops.contains("(Rosalind Franklin)"));
    assert!(rendered_ops.contains("(Canada)"));
    assert!(rendered_ops.contains("(Biology, Computing)"));
    assert!(rendered_ops.contains("(475.50)"));
    assert!(!rendered_ops.contains("Please wait"));
}

#[test]
fn dynamic_xfa_single_xdp_stream_and_missing_datasets_and_owner_encrypted_roundtrip() {
    // Part A: Single-stream <xdp:xdp> without initial <xfa:datasets>, plus owner-password encryption!
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut page = Dictionary::new();
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set("Parent", Object::Reference(pages_id));
    page.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ]),
    );
    let page_id = doc.add_object(Object::Dictionary(page));
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Count", Object::Integer(1));
    pages.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    doc.objects.insert(pages_id, Object::Dictionary(pages));

    let single_xdp = r#"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
  <template xmlns="http://www.xfa.org/schema/xfa-template/3.0/">
    <subform name="Intake">
      <field name="PatientName">
        <caption><value><text>Patient Name</text></value></caption>
        <ui><textEdit/></ui>
        <value><text>Default Patient</text></value>
      </field>
      <field name="Consent">
        <caption><value><text>Consent Signed</text></value></caption>
        <ui><checkButton/></ui>
      </field>
    </subform>
  </template>
</xdp:xdp>"#;

    let xdp_bytes = single_xdp.as_bytes().to_vec();
    let mut xdp_dict = Dictionary::new();
    xdp_dict.set("Length", Object::Integer(xdp_bytes.len() as i64));
    let xdp_id = doc.add_object(Object::Stream(Stream::new(xdp_dict, xdp_bytes)));

    let mut af = Dictionary::new();
    af.set("Fields", Object::Array(vec![]));
    af.set("XFA", Object::Reference(xdp_id));
    let af_id = doc.add_object(Object::Dictionary(af));

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    catalog.set("AcroForm", Object::Reference(af_id));
    let catalog_id = doc.add_object(Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::String(b"0123456789abcdef".to_vec(), StringFormat::Hexadecimal),
            Object::String(b"0123456789abcdef".to_vec(), StringFormat::Hexadecimal),
        ]),
    );

    let crypt_filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let state = EncryptionState::try_from(EncryptionVersion::V4 {
        document: &doc,
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: "owner-xfa-password",
        user_password: "",
        permissions: Permissions::PRINTABLE | Permissions::FILLABLE,
    })
    .expect("build encryption state");
    doc.encrypt(&state).expect("encrypt dynamic XFA pdf");

    let mut encrypted_raw = Vec::new();
    doc.save_to(&mut encrypted_raw).unwrap();

    let trust = WebTrustProvider::default();
    let insp = inspect_pdf(&encrypted_raw, Some("encrypted-xfa.pdf"), &trust)
        .expect("owner-encrypted XFA should auto-unlock");
    assert!(insp.has_forms);
    assert!(insp.diagnostics.iter().any(|d| d.code == "PDF_OWNER_ENCRYPTED"));
    assert!(insp.diagnostics.iter().any(|d| d.code == "PDF_XFA_DYNAMIC"));
    let xfa = insp.xfa_form.as_ref().unwrap();
    assert!(!xfa.has_datasets);
    assert_eq!(
        xfa.fields[0].value,
        FormFieldValue::Text("Default Patient".into())
    );

    let updates = vec![
        FormFieldUpdate {
            field_name: "Intake.PatientName".into(),
            value: FormFieldValue::Text("Alan Turing".into()),
        },
        FormFieldUpdate {
            field_name: "Intake.Consent".into(),
            value: FormFieldValue::Bool(true),
        },
    ];
    let updated = apply_form_updates(&encrypted_raw, &updates)
        .expect("encrypted single-stream XFA update should succeed");
    assert!(updated.starts_with(&encrypted_raw));

    let reloaded = inspect_pdf(&updated, Some("encrypted-xfa.filled.pdf"), &trust)
        .expect("re-inspect updated encrypted XFA");
    assert!(reloaded
        .diagnostics
        .iter()
        .any(|d| d.code == "PDF_OWNER_ENCRYPTED"));
    let xfa2 = reloaded.xfa_form.as_ref().unwrap();
    assert!(xfa2.has_datasets);
    assert_eq!(
        xfa2.fields
            .iter()
            .find(|f| f.name == "Intake.PatientName")
            .unwrap()
            .value,
        FormFieldValue::Text("Alan Turing".into())
    );
    assert_eq!(
        xfa2.fields
            .iter()
            .find(|f| f.name == "Intake.Consent")
            .unwrap()
            .value,
        FormFieldValue::Bool(true)
    );

    // Part B: Packet-array Dynamic XFA without an initial datasets packet splices one in cleanly!
    let mut doc_no_ds = Document::with_version("1.7");
    let p_id = doc_no_ds.new_object_id();
    let mut pg = Dictionary::new();
    pg.set("Type", Object::Name(b"Page".to_vec()));
    pg.set("Parent", Object::Reference(p_id));
    pg.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ]),
    );
    let pg_id = doc_no_ds.add_object(Object::Dictionary(pg));
    let mut pgs = Dictionary::new();
    pgs.set("Type", Object::Name(b"Pages".to_vec()));
    pgs.set("Count", Object::Integer(1));
    pgs.set("Kids", Object::Array(vec![Object::Reference(pg_id)]));
    doc_no_ds.objects.insert(p_id, Object::Dictionary(pgs));

    let tmpl_only = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="BlankForm"><field name="Note"><caption><value><text>Note</text></value></caption><ui><textEdit/></ui></field></subform></template>"#.as_bytes().to_vec();
    let mut td = Dictionary::new();
    td.set("Length", Object::Integer(tmpl_only.len() as i64));
    let tid = doc_no_ds.add_object(Object::Stream(Stream::new(td, tmpl_only)));
    let post = b"</xdp:xdp>".to_vec();
    let mut pd = Dictionary::new();
    pd.set("Length", Object::Integer(post.len() as i64));
    let pid = doc_no_ds.add_object(Object::Stream(Stream::new(pd, post)));

    let mut af2 = Dictionary::new();
    af2.set("Fields", Object::Array(vec![]));
    af2.set(
        "XFA",
        Object::Array(vec![
            Object::String(b"template".to_vec(), StringFormat::Literal),
            Object::Reference(tid),
            Object::String(b"postamble".to_vec(), StringFormat::Literal),
            Object::Reference(pid),
        ]),
    );
    let af2_id = doc_no_ds.add_object(Object::Dictionary(af2));
    let mut cat2 = Dictionary::new();
    cat2.set("Type", Object::Name(b"Catalog".to_vec()));
    cat2.set("Pages", Object::Reference(p_id));
    cat2.set("AcroForm", Object::Reference(af2_id));
    let cat2_id = doc_no_ds.add_object(Object::Dictionary(cat2));
    doc_no_ds.trailer.set("Root", Object::Reference(cat2_id));

    let mut raw2 = Vec::new();
    doc_no_ds.save_to(&mut raw2).unwrap();
    let updated2 = apply_form_updates(
        &raw2,
        &[FormFieldUpdate {
            field_name: "BlankForm.Note".into(),
            value: FormFieldValue::Text("Created datasets packet".into()),
        }],
    )
    .expect("splicing datasets packet should succeed");
    let insp2 = inspect_pdf(&updated2, Some("spliced.pdf"), &trust).unwrap();
    let xfa_spliced = insp2.xfa_form.as_ref().unwrap();
    assert!(xfa_spliced.has_datasets);
    assert_eq!(
        xfa_spliced.fields[0].value,
        FormFieldValue::Text("Created datasets packet".into())
    );
}

#[test]
fn flat_pdf_overlays_incremental_roundtrip_edit_delete_and_flatten() {
    // Build a flat PDF with an existing /Link annotation that must survive both modes
    let mut doc = Document::load_mem(&orb_pdf::fixture::generate_flat_form_pdf()).unwrap();
    let page_id = *doc.get_pages().values().next().unwrap();
    let mut link = Dictionary::new();
    link.set("Type", Object::Name(b"Annot".to_vec()));
    link.set("Subtype", Object::Name(b"Link".to_vec()));
    link.set(
        "Rect",
        Object::Array(vec![
            Object::Integer(54),
            Object::Integer(50),
            Object::Integer(180),
            Object::Integer(68),
        ]),
    );
    let link_id = doc.add_object(Object::Dictionary(link));
    doc.get_dictionary_mut(page_id)
        .unwrap()
        .set("Annots", Object::Array(vec![Object::Reference(link_id)]));
    let mut flat_bytes = Vec::new();
    doc.save_to(&mut flat_bytes).unwrap();

    let trust = WebTrustProvider::default();
    let initial = inspect_pdf(&flat_bytes, Some("flat.pdf"), &trust).expect("inspect flat pdf");
    assert!(!initial.has_forms);
    assert!(initial.overlays.is_empty());

    let overlays = vec![
        PdfOverlay {
            id: "ovl-text-1".into(),
            page_index: 0,
            kind: PdfOverlayKind::Text,
            rect: [148.0, 624.0, 380.0, 668.0],
            text: "René — €100\nSecond Line".into(),
            font_size: 12.0,
            font: PdfOverlayFont::Courier,
            bold: true,
            color: PdfOverlayColor::Blue,
        },
        PdfOverlay {
            id: "ovl-check-1".into(),
            page_index: 0,
            kind: PdfOverlayKind::Checkmark,
            rect: [148.0, 488.0, 162.0, 502.0],
            text: String::new(),
            font_size: 12.0,
            font: PdfOverlayFont::Helvetica,
            bold: false,
            color: PdfOverlayColor::Black,
        },
        PdfOverlay {
            id: "ovl-cross-1".into(),
            page_index: 0,
            kind: PdfOverlayKind::Cross,
            rect: [236.0, 488.0, 250.0, 502.0],
            text: String::new(),
            font_size: 12.0,
            font: PdfOverlayFont::Helvetica,
            bold: false,
            color: PdfOverlayColor::Red,
        },
        PdfOverlay {
            id: "ovl-dot-1".into(),
            page_index: 0,
            kind: PdfOverlayKind::Dot,
            rect: [148.0, 434.0, 160.0, 446.0],
            text: String::new(),
            font_size: 10.0,
            font: PdfOverlayFont::Helvetica,
            bold: false,
            color: PdfOverlayColor::Black,
        },
        PdfOverlay {
            id: "ovl-white-1".into(),
            page_index: 0,
            kind: PdfOverlayKind::Whiteout,
            rect: [140.0, 620.0, 390.0, 672.0],
            text: String::new(),
            font_size: 12.0,
            font: PdfOverlayFont::Helvetica,
            bold: false,
            color: PdfOverlayColor::Black,
        },
    ];

    // 1. Editable incremental update
    let rev1 = export_pdf_edits(&flat_bytes, &[], &overlays, PdfExportMode::Incremental)
        .expect("incremental overlay export failed");
    assert!(rev1.starts_with(&flat_bytes), "incremental update must preserve original bytes");

    let insp1 = inspect_pdf(&rev1, Some("flat.filled.pdf"), &trust).expect("re-inspect rev1");
    assert_eq!(insp1.overlays.len(), 5);
    let rt_text = insp1
        .overlays
        .iter()
        .find(|o| o.id == "ovl-text-1")
        .expect("text overlay must round-trip");
    assert_eq!(rt_text.text, "René — €100\nSecond Line");
    assert_eq!(rt_text.font, PdfOverlayFont::Courier);
    assert!(rt_text.bold);
    assert_eq!(rt_text.color, PdfOverlayColor::Blue);

    // Check /Link preserved and WinAnsi escapes written into /AP /N
    let rev1_doc = Document::load_mem(&rev1).unwrap();
    let p1_id = *rev1_doc.get_pages().values().next().unwrap();
    let p1_annots = rev1_doc
        .get_dictionary(p1_id)
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(p1_annots.len(), 6, "1 /Link + 5 overlay annotations expected");
    let mut found_link = false;
    let mut found_winansi_text = false;
    for a in p1_annots {
        let d = rev1_doc.get_dictionary(a.as_reference().unwrap()).unwrap();
        let sub = d.get(b"Subtype").unwrap().as_name().unwrap();
        if sub == b"Link" {
            found_link = true;
        }
        if sub == b"FreeText" {
            let ap_ref = d
                .get(b"AP")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"N")
                .unwrap()
                .as_reference()
                .unwrap();
            let ap_stream = rev1_doc.get_object(ap_ref).unwrap().as_stream().unwrap();
            let ap_str = String::from_utf8_lossy(&ap_stream.content);
            if ap_str.contains("\\351") && ap_str.contains("\\227") && ap_str.contains("\\200") {
                found_winansi_text = true;
            }
        }
    }
    assert!(found_link, "existing /Link annotation must survive incremental overlay save");
    assert!(found_winansi_text, "FreeText /AP /N must contain WinAnsi-escaped Unicode text");

    // 2. Second incremental update: edit text, move whiteout, delete Cross
    let mut edited = insp1.overlays.clone();
    edited.retain(|o| o.id != "ovl-cross-1");
    for o in &mut edited {
        if o.id == "ovl-text-1" {
            o.text = "Ada Lovelace".into();
        }
        if o.id == "ovl-white-1" {
            o.rect = [142.0, 622.0, 392.0, 674.0];
        }
    }
    let rev2 = export_pdf_edits(&rev1, &[], &edited, PdfExportMode::Incremental)
        .expect("second incremental overlay update failed");
    assert!(rev2.starts_with(&rev1));
    let insp2 = inspect_pdf(&rev2, Some("flat.rev2.pdf"), &trust).expect("re-inspect rev2");
    assert_eq!(insp2.overlays.len(), 4);
    assert!(insp2.overlays.iter().all(|o| o.id != "ovl-cross-1"));
    assert_eq!(
        insp2.overlays.iter().find(|o| o.id == "ovl-text-1").unwrap().text,
        "Ada Lovelace"
    );

    // 3. Flattened export: bakes overlays (whiteout first, then text/marks) and preserves /Link
    let flattened = export_pdf_edits(&rev2, &[], &edited, PdfExportMode::Flattened)
        .expect("flatten overlays failed");
    let flat_insp = inspect_pdf(&flattened, Some("flat.flattened.pdf"), &trust)
        .expect("inspect flattened overlay pdf");
    assert!(flat_insp.overlays.is_empty(), "flattened PDF must have 0 /OrbOverlay annotations");

    let flat_doc = Document::load_mem(&flattened).unwrap();
    let fp1_id = *flat_doc.get_pages().values().next().unwrap();
    let fp1_dict = flat_doc.get_dictionary(fp1_id).unwrap();

    // Only /Link survives in /Annots
    let fp1_annots = fp1_dict.get(b"Annots").unwrap().as_array().unwrap();
    assert_eq!(fp1_annots.len(), 1);
    let kept = flat_doc
        .get_dictionary(fp1_annots[0].as_reference().unwrap())
        .unwrap();
    assert_eq!(kept.get(b"Subtype").unwrap().as_name().unwrap(), b"Link");

    // Verify whiteout XObject (/OrbOvl0) is painted BEFORE text/marks and contains 1 1 1 rg fill
    let xobjs = fp1_dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap();
    let ovl0_ref = xobjs.get(b"OrbOvl0").unwrap().as_reference().unwrap();
    let ovl0_stream = flat_doc.get_object(ovl0_ref).unwrap().as_stream().unwrap();
    let ovl0_bytes = ovl0_stream
        .decompressed_content()
        .unwrap_or_else(|_| ovl0_stream.content.clone());
    let ovl0_str = String::from_utf8_lossy(&ovl0_bytes);
    assert!(
        ovl0_str.contains("1 1 1 rg"),
        "OrbOvl0 must be whiteout painted first, got: {ovl0_str}"
    );

    let mut all_baked = String::new();
    for (_name, obj_ref) in xobjs.iter() {
        let s = flat_doc
            .get_object(obj_ref.as_reference().unwrap())
            .unwrap()
            .as_stream()
            .unwrap();
        let d = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
        all_baked.push_str(&String::from_utf8_lossy(&d));
        all_baked.push('\n');
    }
    assert!(all_baked.contains("(Ada Lovelace)"), "baked XObjects must contain overlay text");

    // Content stream wraps original in q ... Q and draws /OrbOvl0 before /OrbOvl1
    let contents = fp1_dict.get(b"Contents").unwrap().as_array().unwrap();
    let last_stream = flat_doc
        .get_object(contents.last().unwrap().as_reference().unwrap())
        .unwrap()
        .as_stream()
        .unwrap();
    let last_str = String::from_utf8_lossy(&last_stream.content);
    assert!(last_str.starts_with("Q\n"));
    let pos0 = last_str.find("/OrbOvl0 Do").expect("/OrbOvl0 Do missing");
    let pos1 = last_str.find("/OrbOvl1 Do").expect("/OrbOvl1 Do missing");
    assert!(pos0 < pos1, "whiteout /OrbOvl0 must be drawn before /OrbOvl1");
}

#[test]
fn overlays_support_rotated_pages_and_owner_encrypted_flat_pdfs() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut page_ids = Vec::new();
    for rot in [90i64, 180, 270] {
        let mut p = Dictionary::new();
        p.set("Type", Object::Name(b"Page".to_vec()));
        p.set("Parent", Object::Reference(pages_id));
        p.set("Rotate", Object::Integer(rot));
        p.set(
            "MediaBox",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(612),
                Object::Integer(792),
            ]),
        );
        page_ids.push(Object::Reference(doc.add_object(Object::Dictionary(p))));
    }
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Count", Object::Integer(3));
    pages.set("Kids", Object::Array(page_ids));
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let mut cat = Dictionary::new();
    cat.set("Type", Object::Name(b"Catalog".to_vec()));
    cat.set("Pages", Object::Reference(pages_id));
    let cat_id = doc.add_object(Object::Dictionary(cat));
    doc.trailer.set("Root", Object::Reference(cat_id));
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::String(b"0123456789abcdef".to_vec(), StringFormat::Hexadecimal),
            Object::String(b"0123456789abcdef".to_vec(), StringFormat::Hexadecimal),
        ]),
    );

    let crypt_filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let enc_state = EncryptionState::try_from(EncryptionVersion::V4 {
        document: &doc,
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: "owner-secret-flat",
        user_password: "",
        permissions: Permissions::PRINTABLE,
    })
    .expect("encryption state");
    doc.encrypt(&enc_state).expect("encrypt rotated flat pdf");

    let mut enc_bytes = Vec::new();
    doc.save_to(&mut enc_bytes).unwrap();

    let mut overlays = Vec::new();
    for page_idx in 0..3 {
        overlays.push(PdfOverlay {
            id: format!("rot-txt-{page_idx}"),
            page_index: page_idx,
            kind: PdfOverlayKind::Text,
            rect: [100.0, 200.0, 240.0, 240.0],
            text: format!("Page {page_idx} Rotated"),
            font_size: 11.0,
            font: PdfOverlayFont::Times,
            bold: false,
            color: PdfOverlayColor::Black,
        });
        overlays.push(PdfOverlay {
            id: format!("rot-chk-{page_idx}"),
            page_index: page_idx,
            kind: PdfOverlayKind::Checkmark,
            rect: [300.0, 300.0, 320.0, 320.0],
            text: String::new(),
            font_size: 12.0,
            font: PdfOverlayFont::Helvetica,
            bold: false,
            color: PdfOverlayColor::Blue,
        });
    }

    let trust = WebTrustProvider::default();

    // Incremental update on AES-128 owner-encrypted rotated PDF
    let inc = export_pdf_edits(&enc_bytes, &[], &overlays, PdfExportMode::Incremental)
        .expect("incremental overlay on encrypted rotated PDF failed");
    assert!(inc.starts_with(&enc_bytes));

    let inc_insp = inspect_pdf(&inc, Some("rot.filled.pdf"), &trust)
        .expect("inspect encrypted rotated overlay PDF");
    assert_eq!(inc_insp.page_count, 3);
    assert_eq!(inc_insp.overlays.len(), 6);
    assert_eq!(inc_insp.pages[0].rotation, 90);
    assert_eq!(inc_insp.pages[1].rotation, 180);
    assert_eq!(inc_insp.pages[2].rotation, 270);

    // Flattened export on AES-128 owner-encrypted rotated PDF
    let flat = export_pdf_edits(&enc_bytes, &[], &overlays, PdfExportMode::Flattened)
        .expect("flatten overlay on encrypted rotated PDF failed");
    let flat_insp = inspect_pdf(&flat, Some("rot.flattened.pdf"), &trust)
        .expect("inspect flattened rotated PDF");
    assert!(flat_insp.overlays.is_empty());

    let flat_doc = Document::load_mem(&flat).unwrap();
    for (idx, (_pnum, &pid)) in flat_doc.get_pages().iter().enumerate() {
        let pdict = flat_doc.get_dictionary(pid).unwrap();
        let xobjs = pdict
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"XObject")
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(xobjs.len(), 2, "page {idx} should have 2 baked overlay XObjects");
        let x0_ref = xobjs.get(b"OrbOvl0").unwrap().as_reference().unwrap();
        let x0_stream = flat_doc.get_object(x0_ref).unwrap().as_stream().unwrap();
        let x0_bytes = x0_stream
            .decompressed_content()
            .unwrap_or_else(|_| x0_stream.content.clone());
        let x0_str = String::from_utf8_lossy(&x0_bytes);
        assert!(
            x0_str.contains(" cm\n"),
            "rotated page {idx} XObject must contain rotation CTM `cm`, got: {x0_str}"
        );
    }
}

#[test]
fn combined_acroform_and_overlay_edits_export_incrementally_and_flattened() {
    let raw = build_complex_form_pdf();
    let updates = vec![FormFieldUpdate {
        field_name: "MirroredName".into(),
        value: FormFieldValue::Text("Grace Hopper".into()),
    }];
    let overlays = vec![
        PdfOverlay {
            id: "combo-note".into(),
            page_index: 0,
            kind: PdfOverlayKind::Text,
            rect: [60.0, 80.0, 260.0, 108.0],
            text: "Verified by Orb".into(),
            font_size: 11.0,
            font: PdfOverlayFont::Helvetica,
            bold: true,
            color: PdfOverlayColor::Blue,
        },
        PdfOverlay {
            id: "combo-check".into(),
            page_index: 1,
            kind: PdfOverlayKind::Checkmark,
            rect: [80.0, 620.0, 96.0, 636.0],
            text: String::new(),
            font_size: 12.0,
            font: PdfOverlayFont::Helvetica,
            bold: false,
            color: PdfOverlayColor::Black,
        },
    ];

    let trust = WebTrustProvider::default();

    // Combined incremental export
    let inc = export_pdf_edits(&raw, &updates, &overlays, PdfExportMode::Incremental)
        .expect("combined incremental export failed");
    assert!(inc.starts_with(&raw));
    let inc_insp = inspect_pdf(&inc, Some("combo.filled.pdf"), &trust).unwrap();
    assert!(inc_insp.has_forms);
    assert_eq!(
        inc_insp
            .form_fields
            .iter()
            .find(|f| f.name == "MirroredName")
            .unwrap()
            .value,
        FormFieldValue::Text("Grace Hopper".into())
    );
    assert_eq!(inc_insp.overlays.len(), 2);
    assert_eq!(inc_insp.overlays[0].text, "Verified by Orb");
    assert_eq!(inc_insp.overlays[1].page_index, 1);

    // Combined flattened export
    let flat = export_pdf_edits(&raw, &updates, &overlays, PdfExportMode::Flattened)
        .expect("combined flattened export failed");
    let flat_insp = inspect_pdf(&flat, Some("combo.flattened.pdf"), &trust).unwrap();
    assert!(!flat_insp.has_forms);
    assert!(flat_insp.form_fields.is_empty());
    assert!(flat_insp.overlays.is_empty());

    let flat_doc = Document::load_mem(&flat).unwrap();
    let page_ids: Vec<_> = flat_doc.get_pages().into_values().collect();
    let p1_dict = flat_doc.get_dictionary(page_ids[0]).unwrap();
    let xobjs = p1_dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap();
    let mut p1_baked = String::new();
    for (_k, v) in xobjs.iter() {
        let s = flat_doc
            .get_object(v.as_reference().unwrap())
            .unwrap()
            .as_stream()
            .unwrap();
        let d = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
        p1_baked.push_str(&String::from_utf8_lossy(&d));
        p1_baked.push('\n');
    }
    assert!(p1_baked.contains("(Grace Hopper)"), "baked page 1 must include AcroForm text");
    assert!(p1_baked.contains("(Verified by Orb)"), "baked page 1 must include overlay text");
}


