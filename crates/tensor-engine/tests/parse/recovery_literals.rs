use crate::parse::compile_grammar_json;
use tensor_engine::{Language, dump::dump2, parse::parse};

#[test]
fn rejected_tokens_use_compiled_closer_spellings() {
    let mut language = compile_grammar_json(
        r#"{
            "name": "groups",
            "extras": [{"type":"PATTERN","value":"[ ]+"}],
            "rules": {
                "document": {"type":"CHOICE","members":[
                    {"type":"SYMBOL","name":"group"},
                    {"type":"SYMBOL","name":"tag"},
                    {"type":"SYMBOL","name":"element"}
                ]},
                "group": {"type":"SEQ","members":[
                    {"type":"STRING","value":"("},
                    {"type":"REPEAT1","content":{"type":"STRING","value":"x"}},
                    {"type":"STRING","value":")"}
                ]},
                "tag": {"type":"SEQ","members":[
                    {"type":"IMMEDIATE_TOKEN","content":{"type":"STRING","value":"<"}},
                    {"type":"REPEAT1","content":{"type":"STRING","value":"x"}},
                    {"type":"STRING","value":"/>"}
                ]},
                "element": {"type":"SEQ","members":[
                    {"type":"STRING","value":"<"},
                    {"type":"REPEAT1","content":{"type":"STRING","value":"x"}},
                    {"type":"STRING","value":">"}
                ]}
            }
        }"#,
        None,
    )
    .unwrap();
    let expected_group = dump2(&parse(&language, b"(x @)"));
    let expected_tag = dump2(&parse(&language, b"<x @/>"));

    let [group_end_id, tag_end_id] = [")", "/>"].map(|spelling| {
        language
            .symbols
            .iter()
            .position(|symbol| symbol.name.as_ref() == spelling)
            .unwrap()
    });
    language.symbols[group_end_id].name = "group_end".into();
    language.symbols[tag_end_id].name = "tag_end".into();

    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for current_language in [&language, &loaded] {
        assert_eq!(
            dump2(&parse(current_language, b"(x @)")),
            expected_group.replace("\t)\t", "\tgroup_end\t")
        );
        assert_eq!(
            dump2(&parse(current_language, b"<x @/>")),
            expected_tag.replace("\t/>\t", "\ttag_end\t")
        );
        let not_closed = dump2(&parse(current_language, b"<x @tag_end"));
        assert!(
            !not_closed.contains("\ttag\t"),
            "mutated symbol name must not match as literal closer:\n{not_closed}"
        );
    }
}

#[test]
fn recovery_preserves_observed_lexical_identity() {
    let language = crate::parse::cached_language(crate::parse::Grammar::C);

    let source = b"void f(){\nif(a){}\n#ifdef B\nelse{}\n#endif\nelse{}\n}\n";
    let tree = parse(language, source);
    // Frozen ta-oracle-new a29d1592: identifier cannot take the insertion slot
    // by first reinterpreting the real prefix as a type declaration.
    assert_eq!(
        tree.root_node().to_sexp(),
        concat!(
            "(translation_unit (function_definition type: (primitive_type) declarator: ",
            "(function_declarator declarator: (identifier) parameters: (parameter_list)) body: ",
            "(compound_statement (if_statement condition: (parenthesized_expression (identifier)) ",
            "consequence: (compound_statement)) (preproc_ifdef name: (identifier) (ERROR (identifier)) ",
            "(compound_statement)) (expression_statement (identifier) (MISSING \";\")) (compound_statement))))"
        )
    );
    assert!(dump2(&tree).contains("0.0.2.3.1\t;\t45\t45\t5\t4\t5\t4\t-\ta\t-\t+\t-\t+\t0\n"));
    let source = b"int *x[]={\n#if A\n&foo,\n#endif\n#if B\n&bar,\n#endif\n};\n";
    let tree = parse(language, source);
    assert_eq!(
        tree.root_node().to_sexp(),
        concat!(
            "(translation_unit (declaration type: (primitive_type) declarator: (init_declarator ",
            "declarator: (pointer_declarator declarator: (array_declarator declarator: (identifier))) ",
            "value: (initializer_list (ERROR) (binary_expression left: (identifier) right: (identifier)) ",
            "(ERROR (preproc_directive)) (binary_expression left: (identifier) right: (identifier)) ",
            "(ERROR (preproc_directive))))))"
        )
    );
    // Frozen ta-oracle-new: the missing ';' is inserted after the reduction
    // that admits it, not after the first one recovery happens to reach.
    let tree = parse(language, b"void f(void) {\n  int y\n}\n");
    assert_eq!(
        tree.root_node().to_sexp(),
        concat!(
            "(translation_unit (function_definition type: (primitive_type) declarator: ",
            "(function_declarator declarator: (identifier) parameters: (parameter_list ",
            "(parameter_declaration type: (primitive_type)))) body: (compound_statement ",
            "(declaration type: (primitive_type) declarator: (identifier) (MISSING \";\")))))"
        )
    );
    // The MISSING version's own reductions stop short of completing the root,
    // even above an earlier ERROR, so the EOF pop to that state still merges.
    let tree = parse(language, b"int x;\n@end\n\nNS_END\n");
    assert_eq!(
        tree.root_node().to_sexp(),
        concat!(
            "(translation_unit (declaration type: (primitive_type) declarator: (identifier)) ",
            "(ERROR (UNEXPECTED '@')) (declaration type: (type_identifier) declarator: (identifier) ",
            "(MISSING \";\")))"
        )
    );
    let tree = parse(language, b"@ int x;\n@end\nN\n");
    assert_eq!(
        tree.root_node().to_sexp(),
        concat!(
            "(translation_unit (ERROR (UNEXPECTED '@') (declaration type: (primitive_type) ",
            "declarator: (identifier)) (ERROR (UNEXPECTED '@')) type: (type_identifier) (identifier)))"
        )
    );
}
