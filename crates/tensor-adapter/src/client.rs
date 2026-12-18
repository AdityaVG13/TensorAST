//! Bounded JSON-RPC 2.0 LSP child-process transport.

use crate::protocol::{PositionEncoding, file_uri, merge_objects};
use crate::{AdapterError, AdapterLimits, LspProvider, ReadyNotification};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

pub(crate) struct Client {
    child: Child,
    input: ChildStdin,
    messages: Receiver<Result<Option<Value>, Box<str>>>,
    next_id: u64,
    language_id: Box<str>,
    initialization_options: Option<Value>,
    capabilities: Option<Value>,
    ready_notification: Option<ReadyNotification>,
    deadline: Instant,
    max_message_bytes: usize,
}

impl Client {
    pub(crate) fn spawn(
        provider: &LspProvider,
        project: &Path,
        limits: AdapterLimits,
    ) -> Result<Self, AdapterError> {
        // Explicit provider configuration authorizes this exact executable. No
        // source text, server response or shell expansion can select it.
        let mut command = Command::new(&*provider.program);
        command
            .args(provider.arguments.iter().map(AsRef::as_ref))
            .current_dir(project)
            .envs(
                provider
                    .environment
                    .iter()
                    .map(|(key, value)| (&**key, &**value)),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command
            .spawn()
            .map_err(|error| AdapterError::new(format!("spawn {}: {error}", provider.program)))?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| AdapterError::new("adapter stdin is unavailable"))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::new("adapter stdout is unavailable"))?;
        let (sender, messages) = channel();
        let maximum = limits.max_message_bytes;
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let message = read_message(&mut reader, maximum).map_err(|error| error.0);
                let finished = !matches!(message, Ok(Some(_)));
                if sender.send(message).is_err() || finished {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            messages,
            next_id: 1,
            language_id: provider.language_id.clone(),
            initialization_options: provider.initialization_options.clone(),
            capabilities: provider.capabilities.clone(),
            ready_notification: provider.ready_notification.clone(),
            deadline: Instant::now() + limits.timeout,
            max_message_bytes: limits.max_message_bytes,
        })
    }

    fn send(&mut self, message: &Value) -> Result<(), AdapterError> {
        let body = serde_json::to_vec(message)
            .map_err(|error| AdapterError::new(format!("encode message: {error}")))?;
        if body.len() > self.max_message_bytes {
            return Err(AdapterError::new(
                "outbound message exceeds configured limit",
            ));
        }
        write!(self.input, "Content-Length: {}\r\n\r\n", body.len())
            .and_then(|()| self.input.write_all(&body))
            .and_then(|()| self.input.flush())
            .map_err(|error| AdapterError::new(format!("write message: {error}")))
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, AdapterError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            let message = self.next_message(method)?;
            if message.get("id").and_then(Value::as_u64) != Some(id)
                || message.get("method").is_some()
            {
                continue;
            }
            let object = message
                .as_object()
                .ok_or_else(|| AdapterError::new(format!("{method} response is not an object")))?;
            if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
                return Err(AdapterError::new(format!(
                    "{method} response is not JSON-RPC 2.0"
                )));
            }
            match (object.get("result"), object.get("error")) {
                (Some(_), None) | (None, Some(_)) => {}
                _ => {
                    return Err(AdapterError::new(format!(
                        "{method} response must contain exactly one of result or error"
                    )));
                }
            }
            if let Some(error) = message.get("error") {
                return Err(AdapterError::new(format!("{method} failed: {error}")));
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    pub(crate) fn initialize(&mut self, root: &Path) -> Result<PositionEncoding, AdapterError> {
        let root = file_uri(root)?;
        let mut capabilities = json!({
            "general": {"positionEncodings": ["utf-32", "utf-16", "utf-8"]},
            "textDocument": {
                "synchronization": {},
                "definition": {"linkSupport": true},
                "hover": {"contentFormat": ["plaintext", "markdown"]}
            }
        });
        if let Some(extra) = &self.capabilities {
            merge_objects(&mut capabilities, extra)?;
        }
        let result = self.request(
            "initialize",
            &json!({
                "processId": null,
                "rootUri": root,
                "capabilities": capabilities,
                "workspaceFolders": [{"uri": root, "name": "tensor-workspace"}],
                "initializationOptions": self.initialization_options,
            }),
        )?;
        let encoding = PositionEncoding::negotiate(&result)?;
        self.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}))?;
        Ok(encoding)
    }

    pub(crate) fn reset_deadline(&mut self, timeout: Duration) {
        self.deadline = Instant::now() + timeout;
    }

    pub(crate) fn open(&mut self, uri: &str, source: &str) -> Result<(), AdapterError> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {"textDocument": {
                "uri": uri,
                "languageId": self.language_id,
                "version": 1,
                "text": source,
            }},
        }))
    }

    pub(crate) fn change(
        &mut self,
        uri: &str,
        version: i32,
        source: &str,
    ) -> Result<(), AdapterError> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": uri, "version": version},
                "contentChanges": [{"text": source}],
            },
        }))
    }

    pub(crate) fn close(&mut self, uri: &str) -> Result<(), AdapterError> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": {"textDocument": {"uri": uri}},
        }))
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), AdapterError> {
        let _ = self.request("shutdown", &Value::Null)?;
        self.send(&json!({"jsonrpc": "2.0", "method": "exit", "params": Value::Null}))
    }

    pub(crate) fn definition(
        &mut self,
        uri: &str,
        position: (u32, u32),
    ) -> Result<Value, AdapterError> {
        self.request(
            "textDocument/definition",
            &json!({
                "textDocument": {"uri": uri},
                "position": {"line": position.0, "character": position.1},
            }),
        )
    }

    pub(crate) fn hover(&mut self, uri: &str, position: (u32, u32)) -> Result<Value, AdapterError> {
        self.request(
            "textDocument/hover",
            &json!({
                "textDocument": {"uri": uri},
                "position": {"line": position.0, "character": position.1},
            }),
        )
    }

    pub(crate) fn wait_ready(&mut self) -> Result<(), AdapterError> {
        let Some(ready) = self.ready_notification.clone() else {
            return Ok(());
        };
        loop {
            let message = self.next_message("provider readiness")?;
            if message.get("method").and_then(Value::as_str) == Some(&ready.method)
                && message.pointer(&ready.value_pointer) == Some(&ready.expected)
            {
                return Ok(());
            }
        }
    }

    fn next_message(&mut self, waiting: &str) -> Result<Value, AdapterError> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(AdapterError::new(format!("{waiting} timed out")));
        }
        match self.messages.recv_timeout(remaining) {
            Ok(Ok(Some(message))) => {
                if message.get("id").is_some() && message.get("method").is_some() {
                    let id = message.get("id").cloned().unwrap_or(Value::Null);
                    let response = match message.get("method").and_then(Value::as_str) {
                        Some("workspace/configuration") => json!({
                            "jsonrpc": "2.0", "id": id,
                            "result": message.pointer("/params/items")
                                .and_then(Value::as_array)
                                .map_or_else(Vec::new, |items| vec![Value::Null; items.len()])
                        }),
                        Some("client/registerCapability" | "window/workDoneProgress/create") => {
                            json!({"jsonrpc": "2.0", "id": id, "result": Value::Null})
                        }
                        _ => json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": {"code": -32601, "message": "method not supported"}
                        }),
                    };
                    self.send(&response)?;
                }
                Ok(message)
            }
            Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                Err(AdapterError::new(format!("{waiting}: adapter stream closed")))
            }
            Ok(Err(reason)) => Err(AdapterError::new(reason)),
            Err(RecvTimeoutError::Timeout) => {
                Err(AdapterError::new(format!("{waiting} timed out")))
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_message(reader: &mut impl BufRead, maximum: usize) -> Result<Option<Value>, AdapterError> {
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let read = std::io::Read::take(
            &mut *reader,
            (maximum.saturating_add(1024)).try_into().unwrap_or(u64::MAX),
        )
        .read_until(b'\n', &mut line)
        .map_err(|error| AdapterError::new(format!("read header: {error}")))?;
        if read == 0 {
            return Ok(None);
        }
        if line.len() > maximum.saturating_add(1024) || !line.ends_with(b"\n") {
            return Err(AdapterError::new("adapter header exceeds configured limit"));
        }
        while line.last().is_some_and(|byte| matches!(byte, b'\r' | b'\n')) {
            line.pop();
        }
        if line.is_empty() {
            break;
        }
        let line = std::str::from_utf8(&line)
            .map_err(|_| AdapterError::new("adapter header is not UTF-8"))?;
        if let Some(value) = line
            .get(..15)
            .filter(|key| key.eq_ignore_ascii_case("Content-Length:"))
            .map(|_| &line[15..])
        {
            if length.is_some() {
                return Err(AdapterError::new("duplicate Content-Length in adapter message"));
            }
            length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| AdapterError::new("invalid Content-Length in adapter message"))?,
            );
        }
    }
    let length =
        length.ok_or_else(|| AdapterError::new("adapter message has no Content-Length"))?;
    if length > maximum {
        return Err(AdapterError::new(
            "adapter message exceeds configured limit",
        ));
    }
    let mut body = vec![0_u8; length];
    reader
        .read_exact(&mut body)
        .map_err(|error| AdapterError::new(format!("read message body: {error}")))?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|error| AdapterError::new(format!("decode adapter message: {error}")))
}
