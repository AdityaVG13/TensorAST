//! Focused conformance, ordering, limit, pointer, and round-trip tests for tensor-json.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use tensor_json::{
    ErrorKind, Limits, Map, Number, Value, from_slice, from_slice_with_limits, from_str,
    from_str_with_limits, json, to_string, to_vec,
};

#[test]
fn parses_and_round_trips_rfc8259_values_and_escapes() {
    let input = r#"{"null":null,"t":true,"f":false,"u":18446744073709551615,"i":-9223372036854775808,"neg_zero":-0,"flt":1.0,"exp":-2.5e1,"s":"a\"b\\c\/d\be\fn\nr\rt\t\u0041\uD83D\uDE00"}"#;
    let value = from_str(input).expect("valid JSON");
    assert!(value["null"].is_null());
    assert_eq!(value["t"], true);
    assert_eq!(value["f"], false);
    assert_eq!(value["u"].as_u64(), Some(u64::MAX));
    assert_eq!(value["u"].as_i64(), None);
    assert_eq!(value["i"].as_i64(), Some(i64::MIN));
    assert_eq!(value["i"].as_u64(), None);
    assert_eq!(value["neg_zero"].as_f64().map(f64::is_sign_negative), Some(true));
    assert_eq!(value["flt"], 1.0_f64);
    assert_eq!(value["flt"].as_u64(), None);
    assert_eq!(value["exp"], -25.0_f64);
    assert_eq!(value["s"], "a\"b\\c/d\u{0008}e\u{000C}n\nr\rt\tA😀");

    let serialized = to_string(&value);
    assert!(serialized.contains("\"flt\":1.0"), "{serialized}");
    let reparsed = from_str(&serialized).expect("round-trip");
    assert_eq!(reparsed, value);
    assert_eq!(to_vec(&value), serialized.into_bytes());
}

#[test]
fn rejects_malformed_json_and_invalid_surrogates() {
    let cases = [
        ("", ErrorKind::UnexpectedEof),
        ("{\"a\":1} extra", ErrorKind::TrailingCharacters),
        ("[1,]", ErrorKind::Syntax),
        ("{\"a\":1,}", ErrorKind::Syntax),
        ("{\"a\" 1}", ErrorKind::Syntax),
        ("{\"a\":}", ErrorKind::Syntax),
        ("{\u{0009}\"a\":\u{000c}1}", ErrorKind::Syntax),
        ("\"bad\nnewline\"", ErrorKind::Syntax),
        ("\"bad\\x\"", ErrorKind::InvalidEscape),
        ("\"\\uD83D\"", ErrorKind::InvalidEscape),
        ("\"\\uD83D\\u0041\"", ErrorKind::InvalidEscape),
        ("\"\\uDE00\"", ErrorKind::InvalidEscape),
        ("\"\\u12\"", ErrorKind::InvalidEscape),
        ("01", ErrorKind::InvalidNumber),
        ("-01", ErrorKind::InvalidNumber),
        ("1.", ErrorKind::InvalidNumber),
        ("1e", ErrorKind::InvalidNumber),
        ("1e+", ErrorKind::InvalidNumber),
        ("1e9999", ErrorKind::NumberOutOfRange),
    ];
    for (input, expected) in cases {
        let err = from_str(input).expect_err(&format!("expected error for {input:?}"));
        assert_eq!(err.kind(), expected, "input={input:?} err={err:?}");
    }
    let err = from_slice(&[b'"', 0xff, b'"']).expect_err("invalid utf-8");
    assert_eq!(err.kind(), ErrorKind::InvalidUtf8);
    assert_eq!(err.offset(), 1);
}

#[test]
fn map_preserves_insertion_order_overwrites_duplicates_and_compares_unordered() {
    // Small map (linear path)
    let small = from_str(r#"{"z":1,"a":2,"m":3,"z":"replaced"}"#).expect("small");
    let small_keys: Vec<&str> = small.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(small_keys, vec!["z", "a", "m"]);
    assert_eq!(small["z"], "replaced");
    assert_eq!(small, json!({"m": 3, "z": "replaced", "a": 2}));

    // Large map (> 16 entries, lazy HashMap index path)
    let mut parts: Vec<String> = (0..25).map(|i| format!("\"k{i}\":{i}")).collect();
    parts.push("\"k2\":999".to_owned());
    let large_json = format!("{{{}}}", parts.join(","));
    let large = from_str(&large_json).expect("large");
    let obj = large.as_object().unwrap();
    assert_eq!(obj.len(), 25);
    assert_eq!(obj.keys().nth(2).map(String::as_str), Some("k2"));
    assert_eq!(obj.get("k2"), Some(&json!(999)));

    let mut copy = obj.clone();
    assert_eq!(copy.remove("k0"), Some(json!(0)));
    assert_eq!(copy.len(), 24);
    assert_eq!(copy.get("k2"), Some(&json!(999)));
    assert_eq!(copy.keys().nth(1).map(String::as_str), Some("k2"));
    assert_eq!(copy.get("k24"), Some(&json!(24)));

    let reversed: Map = obj.iter().rev().map(|(k, v)| (k.clone(), v.clone())).collect();
    assert_eq!(&reversed, obj);
}

#[test]
fn enforces_byte_depth_and_value_limits() {
    let err = from_str_with_limits(
        "{\"a\":1}",
        Limits {
            max_bytes: 4,
            ..Limits::default()
        },
    )
    .expect_err("max_bytes");
    assert_eq!(err.kind(), ErrorKind::MaxBytes);

    let err = from_slice_with_limits(
        b"[1,2,3]",
        Limits {
            max_bytes: 3,
            ..Limits::default()
        },
    )
    .expect_err("slice max_bytes");
    assert_eq!(err.kind(), ErrorKind::MaxBytes);

    let err = from_str_with_limits(
        "[[1]]",
        Limits {
            max_depth: 1,
            ..Limits::default()
        },
    )
    .expect_err("max_depth");
    assert_eq!(err.kind(), ErrorKind::MaxDepth);

    let err = from_str_with_limits(
        "[1,2,3]",
        Limits {
            max_values: 3,
            ..Limits::default()
        },
    )
    .expect_err("max_values");
    assert_eq!(err.kind(), ErrorKind::MaxValues);
}

#[test]
fn rfc6901_pointer_and_json_macro_behave_accurately() {
    let mut doc = json!({
        "a/b": ["zero", "one"],
        "m~n": 42,
        "~1": "tilde-one",
        "empty": [],
        "obj": {},
        "flag": true,
        "nil": null,
        "opt": Option::<i32>::None,
    });
    assert_eq!(doc.pointer(""), Some(&doc));
    assert_eq!(doc.pointer("/a~1b/1"), Some(&json!("one")));
    assert_eq!(doc.pointer("/a~1b/01"), None);
    assert_eq!(doc.pointer("/m~0n"), Some(&json!(42)));
    assert_eq!(doc.pointer("/~01"), Some(&json!("tilde-one")));
    assert_eq!(doc.pointer("/~2"), None);
    assert_eq!(doc.pointer("no-slash"), None);

    *doc.pointer_mut("/m~0n").unwrap() = json!(-1);
    assert_eq!(doc["m~n"], -1);
    assert_eq!(doc["missing"], Value::Null);
    doc["added"] = json!(Number::from_f64(2.5).unwrap());
    assert_eq!(doc["added"], 2.5_f64);
    assert_eq!(Number::from_f64(f64::NAN), None);
    assert_eq!(Number::from_f64(f64::INFINITY), None);
}

#[test]
fn round_trips_real_repository_grammar_and_origins() {
    let grammar_text = include_str!("../../../grammars/rust/grammar.json");
    let grammar = from_str(grammar_text).expect("rust grammar.json");
    let encoded = to_string(&grammar);
    let reparsed = from_str(&encoded).expect("reparse rust grammar.json");
    assert_eq!(reparsed, grammar);
    let orig_keys: Vec<&str> = grammar["rules"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let round_keys: Vec<&str> = reparsed["rules"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(orig_keys, round_keys);

    let origins_text = include_str!("../../../grammars/origins.json");
    let origins = from_str(origins_text).expect("origins.json");
    assert_eq!(from_str(&to_string(&origins)).expect("reparse"), origins);
}

#[test]
fn deeply_nested_arrays_and_objects_parse_display_compare_and_drop_iteratively() {
    const DEPTH: usize = 10_000;
    let limits = Limits {
        max_depth: DEPTH,
        max_values: DEPTH * 2 + 16,
        ..Limits::default()
    };

    let mut deep_array = String::with_capacity(DEPTH * 2 + 1);
    for _ in 0..DEPTH {
        deep_array.push('[');
    }
    deep_array.push('0');
    for _ in 0..DEPTH {
        deep_array.push(']');
    }
    let err = from_str_with_limits(
        &deep_array,
        Limits {
            max_depth: DEPTH - 1,
            ..limits
        },
    )
    .expect_err("depth - 1 must refuse");
    assert_eq!(err.kind(), ErrorKind::MaxDepth);

    let parsed_array = from_str_with_limits(&deep_array, limits).expect("deep array parses");
    let cloned_array = parsed_array.clone();
    assert_eq!(cloned_array, parsed_array);
    assert!(format!("{parsed_array:?}").starts_with("Array(["));
    let encoded_array = to_string(&parsed_array);
    assert_eq!(encoded_array, deep_array);
    assert_eq!(format!("{parsed_array}"), encoded_array);
    let reparsed_array = from_str_with_limits(&encoded_array, limits).expect("reparse array");
    assert_eq!(reparsed_array, parsed_array);
    drop(cloned_array);
    drop(reparsed_array);
    drop(parsed_array);

    let mut deep_obj = String::with_capacity(DEPTH * 6 + 1);
    for _ in 0..DEPTH {
        deep_obj.push_str("{\"a\":");
    }
    deep_obj.push('1');
    for _ in 0..DEPTH {
        deep_obj.push('}');
    }
    let parsed_obj = from_str_with_limits(&deep_obj, limits).expect("deep object parses");
    let cloned_obj = parsed_obj.clone();
    assert_eq!(cloned_obj, parsed_obj);
    let cloned_map = parsed_obj.as_object().unwrap().clone();
    assert_eq!(&cloned_map, parsed_obj.as_object().unwrap());
    assert!(format!("{parsed_obj:?}").starts_with("Object({"));
    assert!(format!("{:?}", parsed_obj.as_object().unwrap()).starts_with('{'));
    let encoded_obj = to_string(&parsed_obj);
    assert_eq!(encoded_obj, deep_obj);
    assert_eq!(format!("{parsed_obj}"), encoded_obj);
    let reparsed_obj = from_str_with_limits(&encoded_obj, limits).expect("reparse object");
    assert_eq!(reparsed_obj, parsed_obj);
    assert_eq!(reparsed_obj.as_object(), parsed_obj.as_object());
    drop(cloned_map);
    drop(cloned_obj);
    drop(reparsed_obj);
    drop(parsed_obj);
}

#[test]
#[allow(clippy::nonminimal_bool)]
fn json_macro_handles_compound_expressions_reuse_and_hygiene() {
    let flag = false;
    let object = String::from("shared");
    let items = [1, 2, 3];
    let doc = json!({
        "and": true && flag,
        "or": false || !flag,
        "arr_len": [1, 2].len(),
        "obj_hygiene": object,
        "reused": object,
        "nested": [
            true && !flag,
            false || flag,
            [1, 2,].len(),
            {"inner": true,},
            null,
        ],
        "items": items,
        "nan": f64::NAN,
        "inf": f64::INFINITY,
    });
    assert_eq!(doc["and"], false);
    assert_eq!(doc["or"], true);
    assert_eq!(doc["arr_len"], 2);
    assert_eq!(doc["obj_hygiene"], "shared");
    assert_eq!(doc["reused"], "shared");
    assert_eq!(doc["nested"][0], true);
    assert_eq!(doc["nested"][1], false);
    assert_eq!(doc["nested"][2], 2);
    assert_eq!(doc["nested"][3]["inner"], true);
    assert!(doc["nested"][4].is_null());
    assert_eq!(doc["items"], json!([1, 2, 3]));
    assert!(doc["nan"].is_null());
    assert!(doc["inf"].is_null());
}

#[test]
fn strict_rfc8259_controls_truncated_inputs_and_error_locations() {
    for ctrl in 0_u8..=0x1F {
        let input = format!("\"{}\"", char::from(ctrl));
        let err = from_str(&input).expect_err("control byte must be rejected");
        assert_eq!(err.kind(), ErrorKind::Syntax, "ctrl=0x{ctrl:02x}");
    }
    assert_eq!(from_str("\"\x7f\"").expect("DEL allowed"), "\x7f");
    let nul = from_str("\"\\u0000\"").expect("escaped NUL");
    assert_eq!(nul, "\0");
    assert_eq!(to_string(&nul), "\"\\u0000\"");

    for invalid in [
        "\u{FEFF}1",
        "+1",
        ".5",
        "-",
        "00",
        "-00",
        "1e+a",
        "[,1]",
        "[1 2]",
        "{1:2}",
    ] {
        let err = from_str(invalid).expect_err(&format!("must reject {invalid:?}"));
        assert!(
            matches!(
                err.kind(),
                ErrorKind::Syntax | ErrorKind::InvalidNumber | ErrorKind::UnexpectedEof
            ),
            "input={invalid:?} err={err:?}"
        );
    }

    assert_eq!(from_str("1e00").expect("1e00"), 1.0_f64);
    assert_eq!(from_str("1e+05").expect("1e+05"), 100_000.0_f64);
    let neg_zero = from_str("-0e5").expect("-0e5");
    assert_eq!(neg_zero.as_f64().map(f64::is_sign_negative), Some(true));
    assert_eq!(from_str("1e-9999").expect("underflow"), 0.0_f64);
    assert_eq!(from_str("\"\\uD800\\uDC00\"").expect("U+10000"), "\u{10000}");
    assert_eq!(
        from_str("\"\\uDBFF\\uDFFF\"").expect("U+10FFFF"),
        "\u{10FFFF}"
    );

    for truncated in [
        "{",
        "{\"a\"",
        "{\"a\":",
        "{\"a\":1",
        "{\"a\":1,",
        "[",
        "[1",
        "[1,",
        "tru",
        "nul",
        "fals",
        "\"unterminated",
    ] {
        let err = from_str(truncated).expect_err(&format!("must report EOF for {truncated:?}"));
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof, "input={truncated:?}");
    }
    let eof_over_max_values = from_str_with_limits(
        "[1,",
        Limits {
            max_values: 2,
            ..Limits::default()
        },
    )
    .expect_err("truncated array must report EOF before MaxValues");
    assert_eq!(eof_over_max_values.kind(), ErrorKind::UnexpectedEof);

    let esc_err = from_str("\"\\é\"").expect_err("non-ascii escape");
    assert_eq!(esc_err.kind(), ErrorKind::InvalidEscape);
    assert_eq!(esc_err.offset(), 2);

    assert_eq!(from_str("\"\\uDE00\"").unwrap_err().offset(), 3);
    assert_eq!(from_str("\"\\uD83D\\u0041\"").unwrap_err().offset(), 9);
    assert_eq!(from_str("\"\\u12G4\"").unwrap_err().offset(), 5);

    let utf8_err = from_slice(b"{\n\"a\":\n\"\xff\"}").expect_err("multiline invalid utf-8");
    assert_eq!(utf8_err.kind(), ErrorKind::InvalidUtf8);
    assert_eq!(utf8_err.line(), 3);
    assert_eq!(utf8_err.column(), 2);
}

#[test]
fn float_bit_round_trips_huge_ints_and_pointer_map_edges() {
    let floats = [
        0.0_f64,
        -0.0_f64,
        1.0_f64,
        1e20_f64,
        1e30_f64,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        f64::from_bits(1),
    ];
    for value in floats {
        let encoded = to_string(&json!(value));
        let reparsed = from_str(&encoded).expect("float round-trip");
        assert_eq!(
            reparsed.as_f64().map(f64::to_bits),
            Some(value.to_bits()),
            "value={value:?} encoded={encoded}"
        );
    }
    assert!(to_string(&json!(f64::MAX)).len() < 32);

    let huge_pos = from_str("18446744073709551616").expect("u64::MAX + 1");
    assert!(huge_pos.as_u64().is_none());
    assert!(huge_pos.as_f64().is_some());
    let huge_neg = from_str("-9223372036854775809").expect("i64::MIN - 1");
    assert!(huge_neg.as_i64().is_none());
    assert!(huge_neg.as_f64().is_some());

    assert_eq!(json!(1.0_f64), 1.0_f32);
    assert_ne!(json!(1_u64), 1.0_f32);
    assert_eq!(Value::from(f64::NAN), Value::Null);
    assert_eq!(Value::from(f64::INFINITY), Value::Null);

    let mut doc = json!({
        "": "root-empty-key",
        "a": {"": ["x", "y"]},
    });
    assert_eq!(doc.pointer("/"), Some(&json!("root-empty-key")));
    assert_eq!(doc.pointer("/a/"), Some(&json!(["x", "y"])));
    assert_eq!(doc.pointer("/a//-"), None);
    *doc.pointer_mut("/a//1").unwrap() = json!("updated");
    assert_eq!(doc["a"][""][1], "updated");

    let mut promoted = Value::Null;
    promoted["first"] = json!(1);
    promoted["first"] = json!(2);
    assert_eq!(promoted["first"], 2);
    assert_eq!(promoted.take(), json!({"first": 2}));
    assert!(promoted.is_null());

    let mut map = Map::new();
    for i in 0..24 {
        map.insert(format!("k{i}"), json!(i));
    }
    map.clear();
    assert!(map.is_empty());
    map.insert("small".to_owned(), json!(1));
    assert_eq!(map.get("small"), Some(&json!(1)));
    for i in 0..20 {
        map.insert(format!("n{i}"), json!(i));
    }
    assert_eq!(map.len(), 21);
    assert_eq!(map.get("small"), Some(&json!(1)));
    assert_eq!(map.get("n19"), Some(&json!(19)));
}
