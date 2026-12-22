//! Process-local handles for the two real caller surfaces.
//!
//! Handles are scoped to the calling process, never serialized as durable
//! identity. Dropping the process or closing a handle releases its resources.

use crate::core::{CoreError, CoreSession};
use crate::view_json;
use tensor_json::{Limits, Value, json};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use tensor_epoch::EpochId;
use tensor_lens::Lens;
use tensor_syntax::Language;

static SESSIONS: OnceLock<Mutex<Registry>> = OnceLock::new();

struct Registry {
    next: u64,
    sessions: BTreeMap<u64, CoreSession>,
    capsules: BTreeMap<u64, (u64, tensor_lens::Capsule)>,
}

impl Registry {
    fn next_id(&mut self) -> Result<u64, CoreError> {
        let id = self.next;
        self.next = self.next.checked_add(1).ok_or(CoreError::InvalidNumber)?;
        Ok(id)
    }

    fn session_mut(&mut self, value: Option<&Value>) -> Result<&mut CoreSession, CoreError> {
        self.session_mut_by_id(handle(value)?)
    }

    fn session_mut_by_id(&mut self, id: u64) -> Result<&mut CoreSession, CoreError> {
        self.sessions.get_mut(&id).ok_or(CoreError::UnknownSession)
    }
}

fn registry() -> &'static Mutex<Registry> {
    SESSIONS.get_or_init(|| {
        Mutex::new(Registry {
            next: 1,
            sessions: BTreeMap::new(),
            capsules: BTreeMap::new(),
        })
    })
}

fn lens(value: &str) -> Result<Lens, CoreError> {
    crate::parse_lens(value).map_err(|_| CoreError::InvalidRequest("unknown lens"))
}

fn language(value: &str) -> Result<Language, CoreError> {
    Language::named(value).ok_or(CoreError::UnknownLanguage)
}

fn epoch(value: &str) -> Result<EpochId, CoreError> {
    let invalid_hex = || CoreError::InvalidRequest("epoch must be hex");
    if !value.len().is_multiple_of(2) {
        return Err(invalid_hex());
    }
    let bytes = value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let text = std::str::from_utf8(pair).map_err(|_| invalid_hex())?;
            u8::from_str_radix(text, 16).map_err(|_| invalid_hex())
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| CoreError::InvalidRequest("epoch must be 32 bytes"))?;
    Ok(EpochId::from_bytes(bytes))
}

pub(crate) fn number(value: Option<&Value>) -> Result<usize, CoreError> {
    let value = value
        .and_then(Value::as_u64)
        .ok_or(CoreError::InvalidNumber)?;
    usize::try_from(value).map_err(|_| CoreError::InvalidNumber)
}

pub(crate) fn optional_number(value: Option<&Value>) -> Result<Option<usize>, CoreError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => number(Some(value)).map(Some),
    }
}

pub(crate) fn text<'a>(
    value: Option<&'a Value>,
    field: &'static str,
) -> Result<&'a str, CoreError> {
    value
        .and_then(Value::as_str)
        .ok_or(CoreError::InvalidField(field))
}

pub(crate) fn optional_text<'a>(
    value: Option<&'a Value>,
    field: &'static str,
) -> Result<Option<&'a str>, CoreError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        value => text(value, field).map(Some),
    }
}

pub(crate) fn handle(value: Option<&Value>) -> Result<u64, CoreError> {
    value
        .and_then(Value::as_u64)
        .ok_or(CoreError::UnknownSession)
}

/// Execute one caller-owned core request. This is deliberately synchronous:
/// the host process controls concurrency and calls close explicitly.
#[must_use]
pub fn execute_session(line: &str) -> String {
    let request: Value = match tensor_json::from_str_with_limits(line, Limits::depth_only()) {
        Ok(value) => value,
        Err(error) => return crate::response(Err(error)),
    };
    crate::response(dispatch(&request))
}

pub(crate) fn dispatch(request: &Value) -> Result<Value, CoreError> {
    let op = text(request.get("op"), "op")?;
    let mut registry = registry()
        .lock()
        .map_err(|_| CoreError::InvalidRequest("session registry unavailable"))?;
    match op {
        "core.open" => open_session(&mut registry, request),
        "core.close" => close_session(&mut registry, request),
        "core.ingest" => ingest_file(&mut registry, request),
        "core.replace" => replace_file(&mut registry, request),
        "core.lens" => run_lens(&mut registry, request),
        "core.capsule" => issue_capsule(&mut registry, request),
        "core.rename" => rename_in_session(&mut registry, request),
        "core.commit" => commit_session(&mut registry, request),
        "core.reopen" => reopen_session(&mut registry, request),
        "core.stats" => session_stats(&registry, request),
        _ => Err(CoreError::InvalidRequest("unknown core operation")),
    }
}

fn open_session(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let store = request
        .get("store")
        .and_then(Value::as_str)
        .filter(|store| !store.is_empty())
        .ok_or(CoreError::InvalidRequest("store must be a non-empty path"))?;
    let session = match optional_text(request.get("epoch"), "epoch")? {
        Some(value) => CoreSession::open_at(store, epoch(value)?)?,
        None => CoreSession::open(store)?,
    };
    let id = registry.next_id()?;
    registry.sessions.insert(id, session);
    Ok(json!({"ok":true,"handle":id}))
}

fn close_session(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let id = handle(request.get("handle"))?;
    if registry.sessions.remove(&id).is_none() {
        return Err(CoreError::UnknownSession);
    }
    registry.capsules.retain(|_, (owner, _)| *owner != id);
    Ok(json!({"ok":true}))
}

fn ingest_file(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let session = registry.session_mut(request.get("handle"))?;
    let lang = language(text(request.get("language"), "language")?)?;
    session.ingest(
        text(request.get("path"), "path")?,
        &lang,
        text(request.get("source"), "source")?,
    )?;
    Ok(json!({"ok":true,"files":session.workspace().len()}))
}

fn replace_file(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let session = registry.session_mut(request.get("handle"))?;
    let lang = language(text(request.get("language"), "language")?)?;
    session.replace(
        text(request.get("path"), "path")?,
        &lang,
        text(request.get("source"), "source")?,
    )?;
    Ok(json!({"ok":true}))
}

fn run_lens(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let session = registry.session_mut(request.get("handle"))?;
    let lens = lens(text(request.get("lens"), "lens")?)?;
    let name = text(request.get("name"), "name")?;
    let budget = number(request.get("budget"))?;
    let tokens = optional_number(request.get("tokens"))?;
    session.check_token_budget(lens, name, budget, tokens)?;
    let view = session.lens(lens, name, budget)?;
    Ok(json!({"ok":true,"view":view_json(&view, session.workspace())}))
}

fn issue_capsule(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let id = handle(request.get("handle"))?;
    let session = registry.session_mut_by_id(id)?;
    let lens = lens(text(request.get("lens"), "lens")?)?;
    let name = text(request.get("name"), "name")?;
    let budget = number(request.get("budget"))?;
    let tokens = optional_number(request.get("tokens"))?;
    let expires = request
        .get("expires")
        .and_then(Value::as_u64)
        .ok_or(CoreError::InvalidNumber)?;
    let capsule = session.capsule(lens, name, budget, tokens, expires)?;
    let mut value = view_json(&capsule.view, session.workspace());
    value["capsule"] = json!({
        "expires_epoch": capsule.lease.expires_epoch,
        "frontier": crate::hex(&capsule.lease.frontier),
        "fuel": {"nodes": capsule.fuel.nodes, "tokens": capsule.fuel.tokens},
        "ambiguities": capsule.ambiguities
    });
    let capsule_id = registry.next_id()?;
    registry.capsules.insert(capsule_id, (id, capsule));
    Ok(json!({"ok":true,"capsule":capsule_id,"view":value}))
}

fn rename_in_session(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let id = handle(request.get("handle"))?;
    let old = text(request.get("old"), "old")?;
    let capsule_id = handle(request.get("capsule"))?;
    let (owner, _) = registry
        .capsules
        .get(&capsule_id)
        .ok_or(CoreError::StaleCapsule)?;
    if *owner != id {
        return Err(CoreError::CapsuleTarget);
    }
    let (_, capsule) = registry
        .capsules
        .remove(&capsule_id)
        .ok_or(CoreError::StaleCapsule)?;
    let session = registry.session_mut_by_id(id)?;
    let result = session.rename(
        capsule,
        text(request.get("path"), "path")?,
        old,
        text(request.get("new"), "new")?,
    )?;
    Ok(
        json!({"ok":true,"orbit":result.orbit.to_string(),"replacements":result.replacements,"source":result.source}),
    )
}

fn commit_session(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let session = registry.session_mut(request.get("handle"))?;
    let id = session.commit()?;
    Ok(json!({"ok":true,"epoch":id.hex()}))
}

fn reopen_session(registry: &mut Registry, request: &Value) -> Result<Value, CoreError> {
    let session = registry.session_mut(request.get("handle"))?;
    session.reopen()?;
    Ok(json!({"ok":true,"files":session.workspace().len()}))
}

fn session_stats(registry: &Registry, request: &Value) -> Result<Value, CoreError> {
    let session = registry
        .sessions
        .get(&handle(request.get("handle"))?)
        .ok_or(CoreError::UnknownSession)?;
    let stats = session.cache_stats();
    Ok(json!({
        "ok": true,
        "files": session.workspace().len(),
        "hits": stats.hits,
        "misses": stats.misses,
        "epoch": session.epoch(),
        "parent": session.current().map(EpochId::hex)
    }))
}
