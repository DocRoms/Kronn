use super::*;

fn read(values: &[Value]) -> Value {
    infer(values, &BTreeSet::new())
}

#[test]
fn a_format_names_fields_and_types_and_no_value() {
    let rows = [
        json!({"id": 1, "title": "Secret plan", "score": 2, "tags": ["red"], "owner": null}),
        json!({"id": 2, "title": "Other", "score": 2.5, "tags": [], "owner": "someone"}),
    ];
    let format = read(&rows);
    assert_eq!(
        format,
        json!({"type": "object", "properties": {
            "id": {"type": "integer"}, "title": {"type": "string"}, "score": {"type": "number"},
            "owner": {"type": ["null", "string"]},
            "tags": {"type": "array", "items": {"type": "string"}}}})
    );
    for value in ["Secret", "someone", "red"] {
        assert!(!format.to_string().contains(value), "{value}");
    }
}

#[test]
fn keys_that_are_data_become_a_map_by_themselves_or_when_a_person_says_so() {
    for key in [
        "1482",
        "acme/site",
        "a@b.test",
        "2026-12-01",
        "0f8fad5b-d9cb-469f-a165",
    ] {
        let format = read(&[json!({key: {"open": true}})]);
        assert!(!format.to_string().contains(key), "{key}");
        assert_eq!(
            format["additionalProperties"]["properties"]["open"]["type"],
            "boolean"
        );
    }
    let clients = [json!({"clients": {"Acme": {"sales": 3}, "Globex": {"sales": 4, "late": 1}}})];
    assert!(read(&clients).to_string().contains("Acme"));
    let maps = BTreeSet::from(["clients".to_owned()]);
    let format = infer(&clients, &maps);
    assert!(!format.to_string().contains("Acme"));
    let listed: Vec<String> = fields(&format)
        .into_iter()
        .map(|field| field.path)
        .collect();
    assert_eq!(
        listed,
        [
            "",
            "clients",
            "clients/*",
            "clients/*/late",
            "clients/*/sales"
        ]
    );
    assert!(fields(&format)[1].map);
}

#[test]
fn a_dataset_never_filled_has_no_format_to_read() {
    assert_eq!(read(&[]), json!({}));
}

#[test]
fn a_declared_format_leaves_without_the_values_it_cites() {
    let declared = json!({"type": "object", "default": {"client": "Acme"}, "properties": {
        "default": {"type": "string", "enum": ["Acme", "Globex"], "description": "A client"},
        "enum": {"type": "array", "items": {"const": "Acme", "examples": ["Acme"]}}}});
    assert_eq!(
        bare(&declared),
        json!({"type": "object", "properties": {
        "default": {"type": "string", "description": "A client"},
        "enum": {"type": "array", "items": {}}}})
    );
}
