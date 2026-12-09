use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
use lopdf::{Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream};
use orb_pdf::{
    FormChoiceOption, FormFieldType, FormFieldUpdate, FormFieldValue, PdfError, PdfExportMode,
    TextFieldAlign, WebTrustProvider, apply_form_updates, export_pdf_with_mode, flatten_form_pdf,
    inspect_pdf,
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
