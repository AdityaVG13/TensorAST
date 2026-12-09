use super::{LangFileError, Language, VERSION, compact, decode_borrowed, decode_with_limit};
use crate::{dump::dump2, parse::parse};

#[path = "aggregate_budget.rs"]
mod aggregate_budget;
#[path = "fixture.rs"]
pub(crate) mod fixture;

#[test]
fn aggregate_materialization_budget_refuses_summed_sections_at_a_small_limit() -> Result<(), String> {
    const LIMIT: usize = 32 * 1024;
    aggregate_budget::check_aggregate_budget(LIMIT, decode_borrowed::<LIMIT>, |bytes| {
        decode_with_limit::<LIMIT>(compact::Bytes::owned(bytes))
    })
}
