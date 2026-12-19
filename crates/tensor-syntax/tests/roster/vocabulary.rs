//! Frozen public symbol, field, lookup and metadata tables.
use std::fmt::Write as _;
use tensor_syntax::{Language, SPECS};

use super::{
    checkout_root,
    oracle_text::{escape_oracle_text, first_diff},
};

#[test]
fn shipped_public_vocabularies_match_frozen_oracle_tables() {
    let mut failures = Vec::new();
    for spec in SPECS {
        let vocab_path = checkout_root()
            .join("corpora/engine-vocab-v1")
            .join(format!("{}.tsv", spec.grammar));
        if super::is_extended_tier(spec.name) && !vocab_path.is_file() {
            continue;
        }
        let language = Language::build(spec).activate().expect("shipped language");
        let mut observed = String::from("TA-VOCAB/1\n");
        writeln!(
            observed,
            "C\t{}\t{}",
            language.node_kind_count(),
            language.field_count()
        )
        .unwrap();
        for index in 0..language.node_kind_count() {
            let id = u16::try_from(index).unwrap();
            let name = language.node_kind_for_id(id).expect("public symbol");
            let name = escape_oracle_text(name);
            writeln!(
                observed,
                "S\t{id}\t{name}\t{}\t{}\t{}",
                u8::from(language.node_kind_is_named(id)),
                u8::from(language.node_kind_is_visible(id)),
                u8::from(language.node_kind_is_supertype(id))
            )
            .unwrap();
        }
        for index in 1..=language.field_count() {
            let id = u16::try_from(index).unwrap();
            writeln!(
                observed,
                "F\t{id}\t{}",
                language.field_name_for_id(id).expect("field")
            )
            .unwrap();
        }
        // Observed, not restated: the out-of-table ERROR sentinel of the pinned
        // runtime carries a name and named/visible flags, is not a supertype,
        // and the id one past the table resolves to nothing
        // (`p09/rows/reference.rows` rows `L.kind.355`, and the `E` rows above).
        let error = u16::MAX;
        writeln!(
            observed,
            "E\t{error}\t{}\t{}\t{}\t{}",
            language
                .node_kind_for_id(error)
                .expect("ERROR sentinel has a name"),
            u8::from(language.node_kind_is_named(error)),
            u8::from(language.node_kind_is_visible(error)),
            u8::from(language.node_kind_is_supertype(error))
        )
        .unwrap();
        let past_table = u16::try_from(language.node_kind_count()).unwrap();
        assert!(
            language.node_kind_for_id(past_table).is_none()
                && !language.node_kind_is_named(past_table)
                && !language.node_kind_is_visible(past_table)
                && !language.node_kind_is_supertype(past_table),
            "{}: a kind past the table resolves to nothing and carries no flags",
            spec.name
        );
        let path = checkout_root()
            .join("corpora/engine-vocab-v1")
            .join(format!("{}.tsv", spec.grammar));
        let expected = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        if observed != expected {
            failures.push(format!(
                "{}: {}",
                spec.name,
                first_diff(&expected, &observed)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "shipped public vocabularies differ:\n{}",
        failures.join("\n")
    );
}

#[test]
fn shipped_public_metadata_and_kind_lookups_match_frozen_reference() {
    let mut failures = Vec::new();
    let expected_relations =
        std::fs::read_to_string(checkout_root().join("corpora/engine-vocab-v1/roster.supertypes"))
            .unwrap();
    let mut relations = std::collections::BTreeMap::new();
    for spec in SPECS {
        let lookup_path = checkout_root()
            .join("corpora/engine-vocab-v1")
            .join(format!("{}.lookups", spec.grammar));
        if super::is_extended_tier(spec.name) && !lookup_path.is_file() {
            continue;
        }
        let language = Language::build(spec).activate().expect("shipped language");
        assert!(
            Language::named(spec.name).is_some(),
            "selection identity survives"
        );
        let mut rows = String::new();
        let ids = |row: &[u16]| row.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
        writeln!(rows, "{}\tS\t{}", spec.name, ids(language.supertypes())).unwrap();
        for &id in language.supertypes() {
            writeln!(
                rows,
                "{}\t{id}\t{}",
                spec.name,
                ids(language.subtypes_for_supertype(id))
            )
            .unwrap();
        }
        for id in (0..language.node_kind_count())
            .map(|index| u16::try_from(index).unwrap())
            .chain([u16::MAX])
        {
            if !language.supertypes().contains(&id)
                && !language.subtypes_for_supertype(id).is_empty()
            {
                failures.push(format!("{}: unlisted kind {id} has subtypes", spec.name));
            }
        }
        relations.insert(spec.name, rows);
        let mut observed = String::new();
        writeln!(
            observed,
            "P\t{}\t{:?}\t{:?}",
            language.abi_version(),
            language.name(),
            language
                .metadata()
                .map(|m| (m.major_version, m.minor_version, m.patch_version))
        )
        .unwrap();
        for index in 0..language.node_kind_count() {
            let name = language
                .node_kind_for_id(u16::try_from(index).unwrap())
                .unwrap();
            writeln!(
                observed,
                "{index}\t{name:?}\t{}\t{}",
                language.id_for_node_kind(name, false),
                language.id_for_node_kind(name, true)
            )
            .unwrap();
        }
        writeln!(
            observed,
            "ERROR\t{}\t{}",
            language.id_for_node_kind("ERROR", false),
            language.id_for_node_kind("ERROR", true)
        )
        .unwrap();
        let path = checkout_root()
            .join("corpora/engine-vocab-v1")
            .join(format!("{}.lookups", spec.grammar));
        let expected = std::fs::read_to_string(path).expect("frozen public reference");
        if expected != observed {
            failures.push(format!(
                "{}: {}",
                spec.name,
                first_diff(&expected, &observed)
            ));
        }
    }
    let observed: String = relations.into_values().collect();
    if observed != expected_relations {
        failures.push(first_diff(&expected_relations, &observed));
    }
    assert!(
        failures.is_empty(),
        "public metadata/lookup mismatches:\n{}",
        failures.join("\n")
    );
}
