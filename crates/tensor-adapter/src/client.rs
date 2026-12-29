//! Bounded JSON-RPC 2.0 LSP child-process transport.

use crate::protocol::{
    PositionEncoding, TextDocumentSyncMode, file_uri, merge_objects, validate_text_document_sync,
};
use crate::{AdapterError, AdapterLimits, LspProvider, ReadyNotification};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::time::{Duration, Instant};
use tensor_json::{Limits, Value, from_slice_with_limits, json, to_vec};

/// Bounded capacity of the reader thread's message channel.
const CHANNEL_CAPACITY: usize = 64;

/// Maximum number of inbound messages buffered while an outbound write waits for ack.
const MAX_PENDING_INBOUND: usize = 4096;

/// Short poll slice used by `write_framed` to interleave inbound draining with write acks.
const WRITE_POLL_SLICE: Duration = Duration::from_millis(5);

/// Maximum number of header lines accepted before the blank header separator.
const MAX_HEADER_LINES: usize = 64;

/// Maximum total header bytes accepted for one LSP message.
const MAX_HEADER_BYTES: usize = 16 * 1024;

/// Maximum grace period spent waiting for a server to exit after `exit`.
const SHUTDOWN_GRACE_MAX: Duration = Duration::from_secs(1);

/// Poll interval while waiting for graceful child exit.
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(10);

type ReaderMessage = Result<Option<(Value, usize)>, Box<str>>;

/// Result of a JSON-RPC 2.0 request when the transport succeeded.
pub(crate) enum RequestOutcome {
    /// Server returned a JSON-RPC `result` value.
    Result(Value),
    /// Server returned a JSON-RPC `error` object (transport remains healthy).
    RpcError(Box<str>),
}

struct WriteJob {
    frame: Vec<u8>,
    ack: SyncSender<Result<(), (ErrorKind, Box<str>)>>,
}

pub(crate) struct Client {
    child: Child,
    writer: Option<SyncSender<WriteJob>>,
    messages: Receiver<ReaderMessage>,
    pending_inbound: VecDeque<ReaderMessage>,
    pending_inbound_bytes: usize,
    next_id: u64,
    language_id: Box<str>,
    initialization_options: Option<Value>,
    capabilities: Option<Value>,
    ready_notification: Option<ReadyNotification>,
    observed_ready: bool,
    deadline: Instant,
    max_message_bytes: usize,
}

fn deadline_from(timeout: Duration) -> Result<Instant, AdapterError> {
    Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| AdapterError::new("adapter timeout overflows clock"))
}

pub(crate) fn encode_message(
    message: &Value,
    max_message_bytes: usize,
) -> Result<Vec<u8>, AdapterError> {
    let body = to_vec(message);
    if body.len() > max_message_bytes {
        return Err(AdapterError::new(
            "outbound message exceeds configured limit",
        ));
    }
    Ok(body)
}

pub(crate) fn encode_open(
    uri: &str,
    language_id: &str,
    source: &str,
    max_message_bytes: usize,
) -> Result<Vec<u8>, AdapterError> {
    encode_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {"textDocument": {
                "uri": uri,
                "languageId": language_id,
                "version": 1,
                "text": source,
            }},
        }),
        max_message_bytes,
    )
}

pub(crate) fn encode_change(
    uri: &str,
    version: i32,
    source: &str,
    sync_mode: TextDocumentSyncMode,
    prev_end: (u32, u32),
    max_message_bytes: usize,
) -> Result<Vec<u8>, AdapterError> {
    let change = match sync_mode {
        TextDocumentSyncMode::Full => json!({"text": source}),
        TextDocumentSyncMode::Incremental => json!({
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": prev_end.0, "character": prev_end.1},
            },
            "text": source,
        }),
    };
    encode_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": uri, "version": version},
                "contentChanges": [change],
            },
        }),
        max_message_bytes,
    )
}

pub(crate) fn encode_close(uri: &str, max_message_bytes: usize) -> Result<Vec<u8>, AdapterError> {
    encode_message(
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": {"textDocument": {"uri": uri}},
        }),
        max_message_bytes,
    )
}

impl Client {
    pub(crate) fn spawn(
        provider: &LspProvider,
        project: &Path,
        limits: AdapterLimits,
    ) -> Result<Self, AdapterError> {
        let deadline = deadline_from(limits.timeout)?;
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
        let (write_tx, write_rx) = sync_channel::<WriteJob>(1);
        std::thread::spawn(move || {
            let mut input = input;
            while let Ok(job) = write_rx.recv() {
                let result = input
                    .write_all(&job.frame)
                    .and_then(|()| input.flush())
                    .map_err(|error| (error.kind(), error.to_string().into_boxed_str()));
                let failed = result.is_err();
                let _ = job.ack.send(result);
                if failed {
                    break;
                }
            }
        });
        let (sender, messages) = sync_channel(CHANNEL_CAPACITY);
        let maximum = limits.max_message_bytes;
        let ready_filter = provider.ready_notification.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let message = read_message(&mut reader, maximum).map_err(|error| error.0);
                if let Ok(Some((ref value, _))) = message
                    && is_unsolicited_notification(value, ready_filter.as_ref())
                {
                    continue;
                }
                let finished = !matches!(message, Ok(Some(_)));
                if sender.send(message).is_err() || finished {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            writer: Some(write_tx),
            messages,
            pending_inbound: VecDeque::new(),
            pending_inbound_bytes: 0,
            next_id: 1,
            language_id: provider.language_id.clone(),
            initialization_options: provider.initialization_options.clone(),
            capabilities: provider.capabilities.clone(),
            ready_notification: provider.ready_notification.clone(),
            observed_ready: false,
            deadline,
            max_message_bytes: limits.max_message_bytes,
        })
    }

    pub(crate) fn kill_and_reap(&mut self) {
        self.writer = None;
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn drain_channel_into_pending(&mut self) -> Result<(), AdapterError> {
        let max_pending_bytes = self
            .max_message_bytes
            .saturating_mul(8)
            .max(8 * 1024 * 1024);
        loop {
            match self.messages.try_recv() {
                Ok(message) => {
                    let body_len = match &message {
                        Ok(Some((value, len))) => {
                            if let Some(ready) = &self.ready_notification
                                && matches_ready(ready, value)
                            {
                                self.observed_ready = true;
                            }
                            *len
                        }
                        _ => 0,
                    };
                    if self.pending_inbound.len() >= MAX_PENDING_INBOUND
                        || self.pending_inbound_bytes.saturating_add(body_len) > max_pending_bytes
                    {
                        self.kill_and_reap();
                        return Err(AdapterError::new(
                            "inbound message queue exceeds configured limit",
                        ));
                    }
                    self.pending_inbound_bytes = self.pending_inbound_bytes.saturating_add(body_len);
                    self.pending_inbound.push_back(message);
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return Ok(()),
            }
        }
    }

    fn pop_pending(&mut self) -> Option<ReaderMessage> {
        let item = self.pending_inbound.pop_front()?;
        if let Ok(Some((_, len))) = &item {
            self.pending_inbound_bytes = self.pending_inbound_bytes.saturating_sub(*len);
        }
        Some(item)
    }

    fn write_framed(&mut self, body: &[u8]) -> Result<(), (Option<ErrorKind>, AdapterError)> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.kill_and_reap();
            return Err((None, AdapterError::new("write message timed out")));
        }
        let Some(writer) = &self.writer else {
            return Err((
                Some(ErrorKind::BrokenPipe),
                AdapterError::new("adapter stdin is closed"),
            ));
        };
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        let mut frame = Vec::with_capacity(header.len().saturating_add(body.len()));
        frame.extend_from_slice(header.as_bytes());
        frame.extend_from_slice(body);
        let (ack_tx, ack_rx) = sync_channel(1);
        if writer.send(WriteJob { frame, ack: ack_tx }).is_err() {
            self.writer = None;
            return Err((
                Some(ErrorKind::BrokenPipe),
                AdapterError::new("adapter stdin is closed"),
            ));
        }
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.kill_and_reap();
                return Err((None, AdapterError::new("write message timed out")));
            }
            let slice = remaining.min(WRITE_POLL_SLICE);
            match ack_rx.recv_timeout(slice) {
                Ok(Ok(())) => return Ok(()),
                Ok(Err((kind, reason))) => {
                    self.writer = None;
                    return Err((
                        Some(kind),
                        AdapterError::new(format!("write message: {reason}")),
                    ));
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Err(error) = self.drain_channel_into_pending() {
                        return Err((None, error));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.writer = None;
                    return Err((
                        Some(ErrorKind::BrokenPipe),
                        AdapterError::new("adapter stdin is closed"),
                    ));
                }
            }
        }
    }

    pub(crate) fn send_raw_bytes(&mut self, body: &[u8]) -> Result<(), AdapterError> {
        self.write_framed(body).map_err(|(_, error)| error)
    }

    fn send(&mut self, message: &Value) -> Result<(), AdapterError> {
        let body = encode_message(message, self.max_message_bytes)?;
        self.send_raw_bytes(&body)
    }

    fn request(&mut self, method: &str, params: Option<&Value>) -> Result<Value, AdapterError> {
        match self.request_outcome(method, params)? {
            RequestOutcome::Result(value) => Ok(value),
            RequestOutcome::RpcError(error) => {
                Err(AdapterError::new(format!("{method} failed: {error}")))
            }
        }
    }

    fn request_outcome(
        &mut self,
        method: &str,
        params: Option<&Value>,
    ) -> Result<RequestOutcome, AdapterError> {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| AdapterError::new("request id overflow"))?;
        let payload = match params {
            Some(params) => json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
            None => json!({"jsonrpc": "2.0", "id": id, "method": method}),
        };
        self.send(&payload)?;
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
                return Ok(RequestOutcome::RpcError(error.to_string().into_boxed_str()));
            }
            return Ok(RequestOutcome::Result(
                message.get("result").cloned().unwrap_or(Value::Null),
            ));
        }
    }

    pub(crate) fn initialize(
        &mut self,
        root: &Path,
        require_sync: bool,
    ) -> Result<(PositionEncoding, Option<TextDocumentSyncMode>), AdapterError> {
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
            Some(&json!({
                "processId": null,
                "rootUri": root,
                "capabilities": capabilities,
                "workspaceFolders": [{"uri": root, "name": "tensor-workspace"}],
                "initializationOptions": self.initialization_options,
            })),
        )?;
        let encoding = PositionEncoding::negotiate(&result)?;
        let sync_mode = if require_sync {
            Some(validate_text_document_sync(&result)?)
        } else {
            None
        };
        self.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}))?;
        Ok((encoding, sync_mode))
    }

    pub(crate) fn reset_deadline(&mut self, timeout: Duration) -> Result<(), AdapterError> {
        self.deadline = deadline_from(timeout)?;
        Ok(())
    }

    pub(crate) fn open(&mut self, uri: &str, source: &str) -> Result<(), AdapterError> {
        let body = encode_open(uri, &self.language_id, source, self.max_message_bytes)?;
        self.send_raw_bytes(&body)
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), AdapterError> {
        let _ = self.request("shutdown", None)?;
        let body = encode_message(
            &json!({"jsonrpc": "2.0", "method": "exit"}),
            self.max_message_bytes,
        )?;
        let write_result = self.write_framed(&body);
        // Drop the writer sender so the writer thread closes child stdin (EOF).
        self.writer = None;
        match write_result {
            Ok(()) => {
                let _ = self.wait_for_graceful_exit();
                Ok(())
            }
            Err((Some(ErrorKind::BrokenPipe), error)) => {
                if self
                    .wait_for_graceful_exit()
                    .is_some_and(|status| status.success())
                {
                    Ok(())
                } else {
                    Err(error)
                }
            }
            Err((_, error)) => Err(error),
        }
    }

    fn wait_for_graceful_exit(&mut self) -> Option<ExitStatus> {
        let grace_end = Instant::now()
            .checked_add(SHUTDOWN_GRACE_MAX)
            .map_or(self.deadline, |cap| cap.min(self.deadline));
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) => {}
                Err(_) => return None,
            }
            let remaining = grace_end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            std::thread::sleep(remaining.min(SHUTDOWN_POLL_INTERVAL));
        }
    }

    pub(crate) fn definition(
        &mut self,
        uri: &str,
        position: (u32, u32),
    ) -> Result<RequestOutcome, AdapterError> {
        self.request_outcome(
            "textDocument/definition",
            Some(&json!({
                "textDocument": {"uri": uri},
                "position": {"line": position.0, "character": position.1},
            })),
        )
    }

    pub(crate) fn hover(
        &mut self,
        uri: &str,
        position: (u32, u32),
    ) -> Result<RequestOutcome, AdapterError> {
        self.request_outcome(
            "textDocument/hover",
            Some(&json!({
                "textDocument": {"uri": uri},
                "position": {"line": position.0, "character": position.1},
            })),
        )
    }

    pub(crate) fn wait_ready(&mut self) -> Result<(), AdapterError> {
        let Some(ready) = self.ready_notification.clone() else {
            return Ok(());
        };
        if self.observed_ready {
            return Ok(());
        }
        loop {
            let message = self.next_message("provider readiness")?;
            if matches_ready(&ready, &message) {
                self.observed_ready = true;
                return Ok(());
            }
        }
    }

    /// Drain all currently queued incoming messages without blocking, replying
    /// to any server-to-client requests so the OS pipe cannot deadlock and
    /// chatty notifications cannot accumulate. Returns `true` if a configured
    /// `readyNotification` has been observed.
    pub(crate) fn drain_pending(&mut self) -> Result<bool, AdapterError> {
        loop {
            if Instant::now() >= self.deadline {
                self.kill_and_reap();
                return Err(AdapterError::new("draining adapter messages timed out"));
            }
            let next = if let Some(item) = self.pop_pending() {
                Ok(item)
            } else {
                self.messages.try_recv()
            };
            match next {
                Ok(Ok(Some((message, _)))) => {
                    if let Some(ready) = &self.ready_notification
                        && matches_ready(ready, &message)
                    {
                        self.observed_ready = true;
                    }
                    self.service_server_request(&message)?;
                }
                Ok(Ok(None)) | Err(TryRecvError::Disconnected) => {
                    return Err(AdapterError::new("adapter stream closed"));
                }
                Ok(Err(reason)) => return Err(AdapterError::new(reason)),
                Err(TryRecvError::Empty) => return Ok(self.observed_ready),
            }
        }
    }

    fn service_server_request(&mut self, message: &Value) -> Result<(), AdapterError> {
        if has_request_id(message) && message.get("method").is_some() {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            let response = match message.get("method").and_then(Value::as_str) {
                Some("workspace/configuration") => {
                    let count = message
                        .pointer("/params/items")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    if count.saturating_mul(5) > self.max_message_bytes {
                        return Err(AdapterError::new(
                            "outbound message exceeds configured limit",
                        ));
                    }
                    json!({
                        "jsonrpc": "2.0", "id": id,
                        "result": vec![Value::Null; count]
                    })
                }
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
        Ok(())
    }

    fn next_message(&mut self, waiting: &str) -> Result<Value, AdapterError> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.kill_and_reap();
            return Err(AdapterError::new(format!("{waiting} timed out")));
        }
        let next = if let Some(item) = self.pop_pending() {
            Ok(item)
        } else {
            self.messages.recv_timeout(remaining)
        };
        match next {
            Ok(Ok(Some((message, _)))) => {
                if let Some(ready) = &self.ready_notification
                    && matches_ready(ready, &message)
                {
                    self.observed_ready = true;
                }
                self.service_server_request(&message)?;
                Ok(message)
            }
            Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                Err(AdapterError::new(format!("{waiting}: adapter stream closed")))
            }
            Ok(Err(reason)) => Err(AdapterError::new(reason)),
            Err(RecvTimeoutError::Timeout) => {
                self.kill_and_reap();
                Err(AdapterError::new(format!("{waiting} timed out")))
            }
        }
    }
}

fn has_request_id(message: &Value) -> bool {
    matches!(message.get("id"), Some(Value::Number(_) | Value::String(_)))
}

fn matches_ready(ready: &ReadyNotification, message: &Value) -> bool {
    !has_request_id(message)
        && message.get("method").and_then(Value::as_str) == Some(ready.method.as_ref())
        && message.pointer(&ready.value_pointer) == Some(&ready.expected)
}

fn is_unsolicited_notification(message: &Value, ready: Option<&ReadyNotification>) -> bool {
    !has_request_id(message)
        && message.get("method").is_some()
        && !ready.is_some_and(|expected| matches_ready(expected, message))
}

impl Drop for Client {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

fn read_message(
    reader: &mut impl BufRead,
    maximum: usize,
) -> Result<Option<(Value, usize)>, AdapterError> {
    let mut length = None;
    let mut header_lines = 0_usize;
    let mut header_bytes = 0_usize;
    let header_budget = MAX_HEADER_BYTES.min(maximum.saturating_add(1024));
    loop {
        let remaining_header = header_budget.saturating_sub(header_bytes);
        if header_lines >= MAX_HEADER_LINES || remaining_header == 0 {
            return Err(AdapterError::new("adapter header exceeds configured limit"));
        }
        let mut line = Vec::new();
        let read = std::io::Read::take(
            &mut *reader,
            remaining_header
                .saturating_add(1)
                .try_into()
                .unwrap_or(u64::MAX),
        )
        .read_until(b'\n', &mut line)
        .map_err(|error| AdapterError::new(format!("read header: {error}")))?;
        if read == 0 {
            return Ok(None);
        }
        header_lines = header_lines.saturating_add(1);
        header_bytes = header_bytes.saturating_add(read);
        if header_bytes > header_budget || !line.ends_with(b"\n") {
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
            let raw = value.trim();
            if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(AdapterError::new(
                    "invalid Content-Length in adapter message",
                ));
            }
            length = Some(
                raw.parse::<usize>()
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
    from_slice_with_limits(
        &body,
        Limits {
            max_bytes: maximum,
            ..Limits::depth_only()
        },
    )
    .map(|value| Some((value, length)))
    .map_err(|error| AdapterError::new(format!("decode adapter message: {error}")))
}
