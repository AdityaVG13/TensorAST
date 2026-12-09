use super::{LangFileError, Language, Query, decode_with_limit};
use crate::{parse::parse, query::QueryCursor};

#[path = "aggregate_budget.rs"]
mod aggregate_budget;
use crate::langfile::budget_tests::fixture;

#[test]
fn prepared_queries_enforce_the_aggregate_budget_at_a_small_limit() -> Result<(), String> {
    const LIMIT: usize = 21_600;
    let language = Language::from_owned_bytes(fixture::literal_langfile()).map_err(|e| e.to_string())?;
    aggregate_budget::check_aggregate_budget(
        &language,
        "source",
        b"x",
        LIMIT,
        decode_with_limit::<LIMIT>,
    )
}
