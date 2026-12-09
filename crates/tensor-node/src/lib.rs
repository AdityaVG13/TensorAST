//! N-API surface over the compiler-free syntax core.
//!
//! The host owns the process; this crate exposes ordinary calls only. There is
//! no server, watcher, background thread or persistent capsule. Parse results
//! are returned as compact S-expressions so JavaScript never needs Rust layout
//! knowledge.

// `#[napi]` macro expansion passes JS strings by value, exposes `napi::Result`
// without `# Errors` doc blocks, and triggers pedantic doc-markdown checks.
#![allow(
    clippy::needless_pass_by_value,
    clippy::missing_errors_doc,
    clippy::doc_markdown
)]
use napi_derive::napi;
use tensor_syntax::Language;

/// Largest count this surface accepts for a node budget, token limit or epoch.
///
/// The documented range is a 32-bit unsigned count; the ceiling is stated in the
/// refusal message so a caller can correct the request.
const MAX_COUNT: f64 = 4_294_967_295.0;

/// Validate one caller-supplied count.
///
/// Reading a `u32` argument directly would coerce through JavaScript `ToUint32`
/// (`napi_get_value_uint32`), so `-1` would arrive as `4294967295`, `1.5` as
/// `1` and `2 ** 32` as `0`. A malformed budget would then silently become a
/// different, still-valid grant instead of a refusal. This surface therefore
/// accepts `f64` and validates before use: non-finite, negative, fractional and
/// out-of-range values refuse.
#[allow(
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn count(value: f64, field: &'static str) -> napi::Result<usize> {
    // Proof for the conversion below: the value is finite, non-negative,
    // integral and bounded by `MAX_COUNT`, so `as usize` is exact.
    if !value.is_finite() || value < 0.0 || value.trunc() != value || value > MAX_COUNT {
        return Err(napi::Error::from_reason(format!(
            "{field} must be a non-negative integer no greater than {}",
            u32::MAX
        )));
    }
    Ok(value as usize)
}

/// Validate an optional count. Absent (`undefined`/`null`) stays absent, which
/// is the documented "no limit" case; a present malformed value refuses.
fn optional_count(value: Option<f64>, field: &'static str) -> napi::Result<Option<usize>> {
    value.map(|value| count(value, field)).transpose()
}

/// Shipped host-selection names, in roster order.
#[napi]
#[must_use]
pub fn language_names() -> Vec<String> {
    Language::all()
        .iter()
        .map(|language| language.selection_name().to_owned())
        .collect()
}

/// Parse one source string and return the root S-expression.
#[napi]
pub fn parse_sexp(language: String, source: String) -> napi::Result<String> {
    tensor_codemode::parse_sexp(&language, &source).map_err(napi::Error::from_reason)
}

/// Parse and run one query, returning capture text in match order.
#[napi]
pub fn query_texts(language: String, source: String, query: String) -> napi::Result<Vec<String>> {
    tensor_codemode::query_texts(&language, &source, &query).map_err(napi::Error::from_reason)
}

/// Materialize one lens and return its JSON view plus receipt.
///
/// Mirrors CodeMode's `lens` op: the view carries frontier, grade, result
/// digest and residue, and `mode` is `exact` or `degrade`.
#[napi]
#[allow(clippy::too_many_arguments)]
pub fn lens_view(
    language: String,
    path: String,
    source: String,
    lens: String,
    name: String,
    budget: f64,
    mode: String,
    tokens: Option<f64>,
) -> napi::Result<String> {
    tensor_codemode::lens_view(
        &language,
        &path,
        &source,
        &lens,
        &name,
        count(budget, "budget")?,
        &mode,
        optional_count(tokens, "tokens")?,
    )
    .map(|view| view.to_string())
    .map_err(napi::Error::from_reason)
}

/// Materialize one capsule: the lens view plus intent, fuel, expiry and
/// workspace ambiguity count.
#[napi]
#[allow(clippy::too_many_arguments)]
pub fn capsule_view(
    language: String,
    path: String,
    source: String,
    lens: String,
    name: String,
    budget: f64,
    mode: String,
    tokens: Option<f64>,
    expires: f64,
) -> napi::Result<String> {
    tensor_codemode::capsule_view(
        &language,
        &path,
        &source,
        &lens,
        &name,
        count(budget, "budget")?,
        &mode,
        optional_count(tokens, "tokens")?,
        u64::try_from(count(expires, "expires")?).unwrap_or(u64::MAX),
    )
    .map(|view| view.to_string())
    .map_err(napi::Error::from_reason)
}

/// Execute one caller-owned core JSON request.
#[napi]
#[must_use]
pub fn core_execute(request: String) -> String {
    tensor_codemode::execute_session(&request)
}

/// Execute a `CodeMode` JSON request, including core session operations.
#[napi]
#[must_use]
pub fn execute(request: String) -> String {
    tensor_codemode::execute(&request)
}
