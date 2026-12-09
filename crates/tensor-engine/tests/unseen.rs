//! Unpublished grammars admit through compile -> language file -> `from_bytes`.
//! Expected trees are authored from the grammar, not from engine dumps.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use crate::support::lang_cache;

use lang_cache::compile_grammar_json;
use tensor_engine::{
    Language,
    dump::dump2,
    parse,
    query::{Query, QueryCursor},
    tree::InputEdit,
};

const LEDGER: &str = r#"{
  "name": "ledger",
  "extras": [],
  "rules": {
    "source": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "entry"}},
    "entry": {
      "type": "SEQ",
      "members": [
        {"type": "FIELD", "name": "key", "content": {"type": "SYMBOL", "name": "name"}},
        {"type": "STRING", "value": ":"},
        {"type": "FIELD", "name": "value", "content": {"type": "SYMBOL", "name": "name"}},
        {"type": "STRING", "value": ";"}
      ]
    },
    "name": {"type": "PATTERN", "value": "[A-Za-z]+"}
  }
}"#;

const SUMS: &str = r#"{
  "name": "sums",
  "extras": [],
  "rules": {
    "source": {"type": "SYMBOL", "name": "expr"},
    "expr": {
      "type": "CHOICE",
      "members": [
        {
          "type": "PREC_LEFT",
          "value": 1,
          "content": {
            "type": "SEQ",
            "members": [
              {"type": "SYMBOL", "name": "expr"},
              {"type": "STRING", "value": "+"},
              {"type": "SYMBOL", "name": "expr"}
            ]
          }
        },
        {"type": "STRING", "value": "x"}
      ]
    }
  }
}"#;

const EMPTY: &str = concat!(
    "TSDUMP/2\n",
    "0\tsource\t0\t0\t0\t0\t0\t0\t-\tn\t-\t-\t-\t-\t0\n",
);
const PAIR: &str = concat!(
    "TSDUMP/2\n",
    "0\tsource\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t1\n",
    "0.0\tentry\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t4\n",
    "0.0.0\tname\t0\t1\t0\t0\t0\t1\tkey\tn\t-\t-\t-\t-\t0\n",
    "0.0.1\t:\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
    "0.0.2\tname\t2\t3\t0\t2\t0\t3\tvalue\tn\t-\t-\t-\t-\t0\n",
    "0.0.3\t;\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
);
const TWO: &str = concat!(
    "TSDUMP/2\n",
    "0\tsource\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t-\t2\n",
    "0.0\tentry\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t4\n",
    "0.0.0\tname\t0\t1\t0\t0\t0\t1\tkey\tn\t-\t-\t-\t-\t0\n",
    "0.0.1\t:\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
    "0.0.2\tname\t2\t3\t0\t2\t0\t3\tvalue\tn\t-\t-\t-\t-\t0\n",
    "0.0.3\t;\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
    "0.1\tentry\t4\t8\t0\t4\t0\t8\t-\tn\t-\t-\t-\t-\t4\n",
    "0.1.0\tname\t4\t5\t0\t4\t0\t5\tkey\tn\t-\t-\t-\t-\t0\n",
    "0.1.1\t:\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
    "0.1.2\tname\t6\t7\t0\t6\t0\t7\tvalue\tn\t-\t-\t-\t-\t0\n",
    "0.1.3\t;\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n",
);
const LONG: &str = concat!(
    "TSDUMP/2\n",
    "0\tsource\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t-\t1\n",
    "0.0\tentry\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t-\t4\n",
    "0.0.0\tname\t0\t2\t0\t0\t0\t2\tkey\tn\t-\t-\t-\t-\t0\n",
    "0.0.1\t:\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
    "0.0.2\tname\t3\t5\t0\t3\t0\t5\tvalue\tn\t-\t-\t-\t-\t0\n",
    "0.0.3\t;\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
);
const EDITED: &str = concat!(
    "TSDUMP/2\n",
    "0\tsource\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t1\n",
    "0.0\tentry\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t4\n",
    "0.0.0\tname\t0\t1\t0\t0\t0\t1\tkey\tn\t-\t-\t-\t-\t0\n",
    "0.0.1\t:\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
    "0.0.2\tname\t2\t4\t0\t2\t0\t4\tvalue\tn\t-\t-\t-\t-\t0\n",
    "0.0.3\t;\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
);

fn load(grammar: &str) -> Language {
    let compiled = compile_grammar_json(grammar, None).expect("unpublished grammar compiles");
    Language::from_bytes(&compiled.to_bytes())
        .expect("admission is a language-file load, not a name")
}

#[test]
fn unpublished_grammars_admit_through_prepared_langfiles() {
    let ledger = load(LEDGER);
    assert_eq!(&*ledger.name, "ledger");
    for (source, expected) in [
        ("", EMPTY),
        ("a:b;", PAIR),
        ("a:b;c:d;", TWO),
        ("ab:cd;", LONG),
    ] {
        assert_eq!(
            dump2(&parse::parse(&ledger, source.as_bytes())),
            expected,
            "{source:?}"
        );
    }
    for damaged in ["a:", ":", "a:b", "a : b ;", "1:b;", "a:b:\n"] {
        assert!(
            parse::parse(&ledger, damaged.as_bytes()).root().has_error(),
            "{damaged:?} must not parse: extras are empty and digits are not names"
        );
    }

    let source = b"a:b;";
    let tree = parse::parse(&ledger, source);
    let query = Query::new(&ledger, "(name) @n").expect("query");
    assert_eq!(
        QueryCursor::new()
            .matches(&query, tree.root(), source)
            .len(),
        2
    );
    let key = tree
        .root()
        .child(0)
        .and_then(|n| n.child_by_field_name("key"));
    let value = tree
        .root()
        .child(0)
        .and_then(|n| n.child_by_field_name("value"));
    assert_eq!(key.map(|n| n.kind()), Some("name"));
    assert_eq!(value.map(|n| n.kind()), Some("name"));

    let mut old = tree.clone();
    old.edit(&InputEdit {
        start_byte: 2,
        old_end_byte: 3,
        new_end_byte: 4,
        start_position: (0, 2),
        old_end_position: (0, 3),
        new_end_position: (0, 4),
    });
    let edited = parse::parse_with_old_tree(&ledger, b"a:zz;", Some(&old));
    assert_eq!(dump2(&edited), EDITED);
    assert_eq!(dump2(&parse::parse(&ledger, b"a:zz;")), EDITED);

    let sums = load(SUMS);
    assert_eq!(&*sums.name, "sums");
    let plus = parse::parse(&sums, b"x+x+x");
    assert!(!plus.root().has_error(), "{}", dump2(&plus));
    assert_eq!(
        lang_cache::named_shape(plus.root()),
        "(source (expr (expr (expr) (expr)) (expr)))"
    );
    assert!(parse::parse(&sums, b"x+").root().has_error());
    assert!(Language::from_bytes(&[0, 1, 2, 3]).is_err());
}
