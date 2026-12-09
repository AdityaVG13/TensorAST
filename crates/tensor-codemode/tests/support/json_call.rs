//! Decode replies from the public JSON entry points used by integration tests.
use serde_json::Value;
use tensor_codemode::execute;

pub(super) fn json_call(request: &Value) -> Value {
    json_reply(execute, request)
}

pub(super) fn json_reply(entry: impl FnOnce(&str) -> String, request: &Value) -> Value {
    serde_json::from_str(&entry(&request.to_string())).expect("codemode JSON reply")
}
