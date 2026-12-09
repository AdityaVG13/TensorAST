//! grammar.json text -> [`InputGrammar`].

use super::{Assoc, Generator, InputGrammar, Prec, PrecOrderEntry, Rule};
use crate::compile::{control::Budget, CompileError};
use serde_json::{Map, Value};

use crate::compile::CompileResult as Result;

/// Parse a grammar description, preserving object declaration order, with the
/// permission shared by the complete compilation.
///
/// # Errors
/// Malformed JSON, unknown rule types, and invalid shapes include a JSON path.
/// Resource refusals are returned unchanged, before decoding or descending.
pub fn from_json(json: &str, budget: &Budget) -> Result<InputGrammar> {
    budget.input("load", json.len())?;
    budget.json_depth("load", json)?;
    let (fields, [rules, reserved]) =
        crate::compile::split_json_object(json, ["rules", "reserved"])
            .map_err(|e| error("$", format!("invalid grammar object: {e}")))?;
    let object = &fields;
    // Unknown top-level properties are ignored, like the reference generator
    // (CLI 0.25.10 generates `{"name","rules","PREC":{..},"zzz":[1]}`); B python
    // v0.20.4's grammar.json carries such a `PREC` table.
    budget.work(
        "load",
        object.len() + usize::from(rules.is_some()) + usize::from(reserved.is_some()),
    )?;
    if let Some(schema) = object.get("$schema") {
        text(schema, "$.$schema")?;
    }
    // Provenance only: generated grammar.json already carries the merged rules
    // of the base grammar (typescript/tsx -> javascript, cpp -> c).
    if let Some(base) = object.get("inherits") {
        text(base, "$.inherits")?;
    }
    let mut grammar = InputGrammar {
        name: text(required(object, "name", "$")?, "$.name")?.into(),
        ..InputGrammar::default()
    };
    grammar.metadata = object.get("metadata").map(metadata).transpose()?;
    let rules = rules.ok_or_else(|| error("$.rules", "missing required property"))?;
    let rules = crate::compile::ordered_members(rules).map_err(|e| error("$.rules", e))?;
    for (name, value) in &rules {
        budget.work("load", 1)?;
        grammar.rules.push((
            name.as_str().into(),
            rule(value, &key("$.rules", name), budget, 1)?,
        ));
    }
    for (name, target) in [
        ("extras", &mut grammar.extras),
        ("externals", &mut grammar.externals),
    ] {
        if let Some(value) = object.get(name) {
            *target = rules_array(value, &key("$", name), budget, 1)?;
        }
    }
    grammar.inline = names(object.get("inline"), "$.inline", budget)?;
    grammar.supertypes = names(object.get("supertypes"), "$.supertypes", budget)?;
    if let Some(value) = object.get("word").filter(|v| !v.is_null()) {
        grammar.word = Some(text(value, "$.word")?.into());
    }
    if let Some(value) = object.get("conflicts") {
        for (i, group) in array(value, "$.conflicts")?.iter().enumerate() {
            grammar
                .conflicts
                .push(names(Some(group), &format!("$.conflicts[{i}]"), budget)?);
        }
    }
    if let Some(value) = object.get("precedences") {
        for (i, group) in array(value, "$.precedences")?.iter().enumerate() {
            let path = format!("$.precedences[{i}]");
            let mut entries = Vec::new();
            for (j, value) in array(group, &path)?.iter().enumerate() {
                let path = format!("{path}[{j}]");
                entries.push(match rule(value, &path, budget, 1)? {
                    Rule::String(name) => PrecOrderEntry::Name(name),
                    Rule::Symbol(name) => PrecOrderEntry::Symbol(name),
                    _ => return Err(error(&path, "expected STRING or SYMBOL precedence entry")),
                });
            }
            grammar.precedences.push(entries);
        }
    }
    grammar.generator = Generator::of(object.contains_key("$schema"), reserved.is_some());
    if let Some(raw) = reserved {
        let sets = crate::compile::ordered_members(raw).map_err(|e| error("$.reserved", e))?;
        for (name, value) in &sets {
            grammar.reserved.push((
                name.as_str().into(),
                rules_array(value, &key("$.reserved", name), budget, 1)?,
            ));
        }
    }
    budget.check("load")?;
    Ok(grammar)
}

fn metadata(value: &Value) -> Result<[u8; 3]> {
    let object = object(value, "$.metadata")?;
    let version = object
        .get("version")
        .map(|value| text(value, "$.metadata.version"));
    let Some(version) = version.transpose()? else {
        return Err(error("$.metadata", "expected version"));
    };
    let parts: Vec<_> = version.split('.').collect();
    if parts.len() != 3 {
        return Err(error("$.metadata.version", "expected major.minor.patch"));
    }
    let mut result = [0; 3];
    for (slot, part) in result.iter_mut().zip(parts) {
        *slot = part
            .parse::<u8>()
            .map_err(|_| error("$.metadata.version", "version components must fit u8"))?;
    }
    Ok(result)
}

fn error(path: &str, message: impl std::fmt::Display) -> CompileError {
    CompileError::new("load", format!("{path}: {message}"))
}

fn key(path: &str, name: &str) -> String {
    // Debug quoting also disambiguates names containing dots or brackets.
    format!("{path}[{name:?}]")
}

fn object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| error(path, "expected an object"))
}

fn array<'a>(value: &'a Value, path: &str) -> Result<&'a [Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| error(path, "expected an array"))
}

fn text<'a>(value: &'a Value, path: &str) -> Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| error(path, "expected a string"))
}

fn required<'a>(object: &'a Map<String, Value>, name: &str, path: &str) -> Result<&'a Value> {
    object
        .get(name)
        .ok_or_else(|| error(&key(path, name), "missing required property"))
}

fn names(value: Option<&Value>, path: &str, budget: &Budget) -> Result<Vec<Box<str>>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let values = array(value, path)?;
    budget.work("load", values.len())?;
    values
        .iter()
        .enumerate()
        .map(|(i, v)| text(v, &format!("{path}[{i}]")).map(Into::into))
        .collect()
}

fn rules_array(value: &Value, path: &str, budget: &Budget, depth: usize) -> Result<Vec<Rule>> {
    let values = array(value, path)?;
    budget.work("load", values.len())?;
    values
        .iter()
        .enumerate()
        .map(|(i, v)| rule(v, &format!("{path}[{i}]"), budget, depth))
        .collect()
}

fn integer(value: &Value, path: &str) -> Result<i32> {
    value
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| error(path, "expected a signed 32-bit integer"))
}

fn precedence(value: &Value, path: &str) -> Result<Prec> {
    if let Some(name) = value.as_str() {
        Ok(Prec::Name(name.into()))
    } else {
        integer(value, path).map(Prec::Int)
    }
}

#[allow(clippy::too_many_lines)]
fn rule(value: &Value, path: &str, budget: &Budget, depth: usize) -> Result<Rule> {
    budget.depth("load", depth)?;
    let object = object(value, path)?;
    let kind = text(required(object, "type", path)?, &key(path, "type"))?;
    let string = |name| -> Result<Box<str>> {
        Ok(text(required(object, name, path)?, &key(path, name))?.into())
    };
    let content = || -> Result<Box<Rule>> {
        Ok(Box::new(rule(
            required(object, "content", path)?,
            &key(path, "content"),
            budget,
            depth + 1,
        )?))
    };
    let parsed = match kind {
        "BLANK" => Rule::Blank,
        "STRING" => Rule::String(string("value")?),
        "SYMBOL" => Rule::Symbol(string("name")?),
        "PATTERN" => Rule::Pattern {
            value: string("value")?,
            flags: match object.get("flags") {
                Some(v) => text(v, &key(path, "flags"))?.into(),
                None => "".into(),
            },
        },
        "SEQ" | "CHOICE" => {
            let members = rules_array(
                required(object, "members", path)?,
                &key(path, "members"),
                budget,
                depth + 1,
            )?;
            if kind == "SEQ" {
                Rule::Seq(members)
            } else {
                Rule::Choice(members)
            }
        }
        "REPEAT" => Rule::Repeat(content()?),
        "REPEAT1" => Rule::Repeat1(content()?),
        "FIELD" => Rule::Field {
            name: string("name")?,
            content: content()?,
        },
        "ALIAS" => Rule::Alias {
            value: string("value")?,
            named: match object.get("named") {
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| error(&key(path, "named"), "expected a boolean"))?,
                None => false,
            },
            content: content()?,
        },
        "PREC" | "PREC_LEFT" | "PREC_RIGHT" => Rule::Prec {
            assoc: match kind {
                "PREC_LEFT" => Some(Assoc::Left),
                "PREC_RIGHT" => Some(Assoc::Right),
                _ => None,
            },
            value: match object.get("value") {
                Some(v) => precedence(v, &key(path, "value"))?,
                None if kind != "PREC" => Prec::Int(0),
                None => return Err(error(&key(path, "value"), "missing precedence value")),
            },
            content: content()?,
        },
        "PREC_DYNAMIC" => Rule::DynamicPrec {
            value: integer(required(object, "value", path)?, &key(path, "value"))?,
            content: content()?,
        },
        "TOKEN" | "IMMEDIATE_TOKEN" => Rule::Token {
            immediate: kind == "IMMEDIATE_TOKEN",
            content: content()?,
        },
        "RESERVED" => Rule::Reserved {
            context: if object.contains_key("context") && !object.contains_key("context_name") {
                string("context")?
            } else {
                string("context_name")?
            },
            content: content()?,
        },
        _ => {
            return Err(error(
                &key(path, "type"),
                format!("unknown rule type {kind:?}"),
            ));
        }
    };
    let allowed: &[&str] = match kind {
        "BLANK" => &["type"],
        "STRING" => &["type", "value"],
        "SYMBOL" => &["type", "name"],
        "PATTERN" => &["type", "value", "flags"],
        "SEQ" | "CHOICE" => &["type", "members"],
        "FIELD" => &["type", "name", "content"],
        "ALIAS" => &["type", "value", "named", "content"],
        "PREC" | "PREC_LEFT" | "PREC_RIGHT" | "PREC_DYNAMIC" => &["type", "value", "content"],
        "RESERVED" => &["type", "context_name", "context", "content"],
        _ => &["type", "content"],
    };
    for name in object.keys() {
        budget.work("load", 1)?;
        if !allowed.contains(&name.as_str()) {
            return Err(error(
                &key(path, name),
                format!("unknown property of {kind}"),
            ));
        }
    }
    Ok(parsed)
}
