//! Programmatic call surface over the syntax core.
//!
//! Each [`execute`] call is one bounded transaction: parse or query one source
//! string and return a JSON result. The binary is a line-oriented adapter for
//! hosts that cannot load N-API; it adds no daemon, watcher or ambient loop.
//! Caller-owned core sessions add immutable storage, receipts, causal caching,
//! explicit semantic edits and atomic commit/reopen through the same call path.

#![forbid(unsafe_code)]

pub use tensor_json::Value;
use tensor_json::{Limits, json};
use tensor_index::Workspace;
use tensor_lens::{Budget, Mode};
use tensor_syntax::StreamingIterator;
use tensor_syntax::{Language, Query, QueryCursor};

mod core;
mod session;
pub use crate::core::{CoreError, CoreSession, RenameResult};
pub use crate::session::execute_session;
pub use tensor_identity;
pub use tensor_lens::{Fuel, Lens};

/// Parse one source string and return its root S-expression.
///
/// # Errors
///
/// Returns an error if `language` is unknown or parsing is refused.
pub fn parse_sexp(language: &str, source: &str) -> Result<String, String> {
    let language =
        Language::named(language).ok_or_else(|| format!("unknown language: {language}"))?;
    let tree = language.try_parse(source).map_err(|e| e.to_string())?;
    Ok(tree.root_node().to_sexp())
}

/// Run one query and return capture text in match order.
///
/// # Errors
///
/// Returns an error if `language` is unknown, parsing is refused, or `pattern`
/// fails to compile.
pub fn query_texts(language: &str, source: &str, pattern: &str) -> Result<Vec<String>, String> {
    let language =
        Language::named(language).ok_or_else(|| format!("unknown language: {language}"))?;
    let tree = language.try_parse(source).map_err(|e| e.to_string())?;
    let query = Query::new(&language, pattern).map_err(|error| error.to_string())?;
    let mut out = Vec::new();
    for matched in QueryCursor::new()
        .matches(&query, tree.root_node(), tree.source())
        .cloned()
    {
        for capture in matched.captures {
            if let Ok(text) = capture.node.utf8_text(tree.source().as_bytes()) {
                out.push(text.to_owned());
            }
        }
    }
    Ok(out)
}

fn parse_lens(lens: &str) -> Result<Lens, String> {
    match lens {
        "definitions" => Ok(Lens::Definitions),
        "calls" => Ok(Lens::Calls),
        "dataflow" => Ok(Lens::Dataflow),
        "fields" => Ok(Lens::Fields),
        "effect" => Ok(Lens::Effect),
        "security" => Ok(Lens::Security),
        "architecture" => Ok(Lens::Architecture),
        "polyglot" => Ok(Lens::Polyglot),
        other => Err(format!("unknown lens: {other}")),
    }
}

fn parse_mode(mode: &str) -> Result<Mode, String> {
    match mode {
        "exact" => Ok(Mode::Exact),
        "degrade" => Ok(Mode::Degrade),
        other => Err(format!("unknown mode: {other}")),
    }
}

fn build_single_file_workspace(
    language: &str,
    path: &str,
    source: &str,
    lens: &str,
    mode: &str,
) -> Result<(Workspace, Lens, Mode), String> {
    let language =
        Language::named(language).ok_or_else(|| format!("unknown language: {language}"))?;
    let lens = parse_lens(lens)?;
    let mode = parse_mode(mode)?;
    let mut workspace = Workspace::new();
    workspace
        .ingest(path, &language, source)
        .map_err(|error| format!("{error:?}"))?;
    Ok((workspace, lens, mode))
}

/// Materialize one lens over a single-file workspace and return its view.
///
/// The view carries the receipt fields a consumer needs to check the result:
/// frontier, grade, result digest and residue. `mode` is `exact` or `degrade`.
///
/// # Errors
///
/// Returns an error if `language`, `lens`, or `mode` is unknown, ingestion
/// fails, or the node/token budget is exceeded.
#[allow(clippy::too_many_arguments)]
pub fn lens_view(
    language: &str,
    path: &str,
    source: &str,
    lens: &str,
    name: &str,
    budget: usize,
    mode: &str,
    tokens: Option<usize>,
) -> Result<Value, String> {
    let (workspace, lens, mode) = build_single_file_workspace(language, path, source, lens, mode)?;
    lens_value(&workspace, lens, name, budget, mode, tokens)
}

fn lens_value(
    workspace: &Workspace,
    lens: Lens,
    name: &str,
    budget: usize,
    mode: Mode,
    tokens: Option<usize>,
) -> Result<Value, String> {
    let plan = lens
        .plan(workspace, name, budget)
        .map_err(|error| error.to_string())?;
    let view = match tokens {
        Some(tokens) => lens.materialize_budgeted(
            workspace,
            name,
            Budget {
                nodes: budget,
                tokens,
            },
            mode,
        ),
        None => lens.materialize_with(workspace, name, budget, mode),
    };
    let view = match view {
        Ok(view) => view,
        Err(error) if !plan.sufficient => {
            return Err(format!(
                "{error}; exact view needs {} nodes and {} edges",
                plan.minimum_budget, plan.edges
            ));
        }
        Err(error) => return Err(error.to_string()),
    };
    let mut value = view_json(&view, workspace);
    value["plan"] = json!({
        "definitions": plan.definitions,
        "nodes": plan.nodes.iter().map(AsRef::as_ref).collect::<Vec<_>>(),
        "edges": plan.edges,
        "fields": plan.fields,
        "minimum_budget": plan.minimum_budget,
        "sufficient": plan.sufficient,
        "grade": plan.grade.label(),
        "estimated_bytes": plan.estimated_bytes,
        "estimated_tokens": plan.estimated_tokens,
    });
    Ok(value)
}

/// Materialize one capsule: the lens view plus intent, fuel, expiry and
/// workspace ambiguity count.
///
/// `fuel` reports what the call actually granted: the node budget and the same
/// token ceiling `intent` names, with `null` for "no token limit" rather than
/// `0`, so an unbounded grant is never reported as zero fuel.
///
/// # Errors
///
/// Returns an error if `language`, `lens`, or `mode` is unknown, ingestion
/// fails, or the node/token budget is exceeded.
#[allow(clippy::too_many_arguments)]
pub fn capsule_view(
    language: &str,
    path: &str,
    source: &str,
    lens: &str,
    name: &str,
    budget: usize,
    mode: &str,
    tokens: Option<usize>,
    expires: u64,
) -> Result<Value, String> {
    let (workspace, lens_kind, mode) =
        build_single_file_workspace(language, path, source, lens, mode)?;
    let mut value = lens_value(&workspace, lens_kind, name, budget, mode, tokens)?;
    value["intent"] = json!({
        "lens": lens,
        "name": name,
        "budget": budget,
        "tokens": tokens,
    });
    value["fuel"] = json!({"nodes": budget, "tokens": tokens});
    value["expires_epoch"] = expires.into();
    value["ambiguous"] = workspace.ambiguities().len().into();
    Ok(value)
}

fn view_json(view: &tensor_lens::View, workspace: &Workspace) -> Value {
    let lens = match view.lens {
        Lens::Definitions => "definitions",
        Lens::Calls => "calls",
        Lens::Dataflow => "dataflow",
        Lens::Fields => "fields",
        Lens::Effect => "effect",
        Lens::Security => "security",
        Lens::Architecture => "architecture",
        Lens::Polyglot => "polyglot",
    };
    let nodes: Vec<Value> = view
        .nodes
        .iter()
        .map(|node| {
            json!({
                "path": node.path.as_ref(),
                "name": node.name.as_ref(),
                "kind": node.kind.as_ref(),
                "language": node.language.as_ref(),
                "start": node.span.start,
                "end": node.span.end,
                "orbit": node.orbit.to_string(),
            })
        })
        .collect();
    let edges: Vec<Value> = view
        .edges
        .iter()
        .map(|edge| {
            json!({
                "path": edge.path.as_ref(),
                "name": edge.name.as_ref(),
                "language": edge.language.as_ref(),
                "target_language": edge.target_language.as_ref(),
                "start": edge.span.start,
                "end": edge.span.end,
                "corroborated": edge.corroborated,
            })
        })
        .collect();

    let fields: Vec<Value> = view
        .fields
        .iter()
        .map(|field| {
            json!({
                "orbit": field.orbit.to_string(),
                "key": field.key.as_ref(),
                "value": field.value.as_ref(),
                "grade": field.grade.label(),
            })
        })
        .collect();
    let modules: Vec<Value> = view
        .modules
        .iter()
        .map(|module| {
            json!({
                "path": module.path.as_ref(),
                "language": module.language.as_ref(),
                "definitions": module.definitions,
            })
        })
        .collect();
    let dependencies: Vec<Value> = view
        .dependencies()
        .iter()
        .map(|path| {
            json!({
                "path": path,
                "digest": workspace
                    .file_digest(path)
                    .map_or_else(String::new, |digest| hex(&digest)),
            })
        })
        .collect();
    json!({
        "lens": lens,
        "nodes": nodes,
        "edges": edges,
        "fields": fields,
        "modules": modules,
        "dependencies": dependencies,
        "hologram": {
            "definitions": view.hologram.definitions,
            "edges": view.hologram.edges,
            "included": view.hologram.included,
            "included_edges": view.hologram.included_edges,
            "fields": view.hologram.fields,
            "included_fields": view.hologram.included_fields,
            "estimated_bytes": view.hologram.estimated_bytes,
            "estimated_tokens": view.hologram.estimated_tokens,
            "grade": view.hologram.grade.label(),
        },
        "receipt": {
            "frontier": hex(&view.receipt.frontier()),
            "grade": view.receipt.grade().label(),
            "result": hex(&view.receipt.result()),
            "residue": view.receipt.residue(),
        },
    })
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

/// Execute one JSON request line. Errors are returned as JSON, never panics.
#[must_use]
pub fn execute(line: &str) -> String {
    let request: Value = match tensor_json::from_str_with_limits(line, Limits::depth_only()) {
        Ok(value) => value,
        Err(error) => return response(Err(error)),
    };
    if request
        .get("op")
        .and_then(Value::as_str)
        .is_some_and(|op| op.starts_with("core."))
    {
        return response(session::dispatch(&request));
    }
    let result = (|| -> Result<Value, String> {
        let text =
            |field| session::text(request.get(field), field).map_err(|error| error.to_string());
        let optional_text = |field| {
            session::optional_text(request.get(field), field).map_err(|error| error.to_string())
        };
        let number =
            |field| session::optional_number(request.get(field)).map_err(|error| error.to_string());
        let op = text("op")?;
        match op {
            "parse" => {
                Ok(json!({"ok":true,"sexp":parse_sexp(text("language")?, text("source")?)?}))
            }
            "query" => Ok(
                json!({"ok":true,"captures":query_texts(text("language")?, text("source")?, text("query")?)?}),
            ),
            "lens" | "capsule" => {
                let language = text("language")?;
                let source = text("source")?;
                let path = optional_text("path")?.unwrap_or("input");
                let lens = text("lens")?;
                let name = text("name")?;
                let budget = number("budget")?.unwrap_or(0);
                let mode = optional_text("mode")?.unwrap_or("exact");
                let tokens = number("tokens")?;
                let expires = u64::try_from(number("expires")?.unwrap_or(0))
                    .map_err(|_| "expires is out of range".to_owned())?;
                let view = if op == "lens" {
                    lens_view(language, path, source, lens, name, budget, mode, tokens)?
                } else {
                    capsule_view(
                        language, path, source, lens, name, budget, mode, tokens, expires,
                    )?
                };
                Ok(json!({"ok":true,"view":view}))
            }
            _ => Err("unknown op".to_owned()),
        }
    })();
    response(result)
}

fn response(result: Result<Value, impl std::fmt::Display>) -> String {
    match result {
        Ok(value) => value.to_string(),
        Err(error) => json!({"ok":false,"error":error.to_string()}).to_string(),
    }
}
