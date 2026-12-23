//! Server health and state: `/system_stats`, `/queue` and `/history`.

use serde_json::Value;

use crate::{ComfyError, FileRef};

const MAX_STATUS_BYTES: usize = 4 * 1024 * 1024;
/// `/history` replies echo the whole prompt back, so they can be large.
const MAX_HISTORY_BYTES: usize = 64 * 1024 * 1024;

/// A GPU (or CPU/MPS device) the server runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    /// `cuda`, `mps`, `cpu`, …
    pub kind: String,
    pub vram_total: u64,
    pub vram_free: u64,
}

/// What `/system_stats` reports; also the health check (a reply means the server is up).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemStats {
    pub os: String,
    pub comfyui_version: Option<String>,
    pub python_version: Option<String>,
    pub ram_total: u64,
    pub ram_free: u64,
    pub devices: Vec<Device>,
}

impl SystemStats {
    pub fn parse(bytes: &[u8]) -> Result<Self, ComfyError> {
        let v: Value = crate::error::parse_json("/system_stats", bytes, MAX_STATUS_BYTES)?;
        let system = v.get("system").ok_or_else(|| ComfyError::Malformed { what: "/system_stats", message: "no system section".into() })?;
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let devices = v
            .get("devices")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|d| Device {
                        name: text(d, "name").unwrap_or_default(),
                        kind: text(d, "type").unwrap_or_default(),
                        vram_total: num(d, "vram_total"),
                        vram_free: num(d, "vram_free"),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            os: text(system, "os").unwrap_or_default(),
            comfyui_version: text(system, "comfyui_version"),
            python_version: text(system, "python_version"),
            ram_total: num(system, "ram_total"),
            ram_free: num(system, "ram_free"),
            devices,
        })
    }

    /// One line for the servers panel, e.g. `NVIDIA GeForce RTX 4090 · 18.2 / 24.0 GB free`.
    pub fn summary(&self) -> String {
        let gb = |b: u64| b as f64 / 1e9;
        match self.devices.first() {
            Some(d) if d.vram_total > 0 => format!("{} · {:.1} / {:.1} GB free", d.name, gb(d.vram_free), gb(d.vram_total)),
            Some(d) => d.name.clone(),
            None => "no device reported".into(),
        }
    }
}

/// Prompts the server is running and waiting to run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueState {
    pub running: Vec<String>,
    pub pending: Vec<String>,
}

impl QueueState {
    /// Reads `/queue`. ComfyUI always sends both lists, empty or not: an answer without them isn't a
    /// queue, let alone an empty one.
    pub fn parse(bytes: &[u8]) -> Result<Self, ComfyError> {
        let v: Value = crate::error::parse_json("/queue", bytes, MAX_HISTORY_BYTES)?;
        // Each entry is `[number, prompt_id, prompt, extra_data, outputs]`.
        let ids = |k: &str| {
            let list = v.get(k).and_then(Value::as_array).ok_or_else(|| ComfyError::Malformed { what: "/queue", message: format!("no {k} list") })?;
            Ok(list.iter().filter_map(|e| e.get(1)?.as_str().map(str::to_owned)).collect())
        };
        Ok(Self { running: ids("queue_running")?, pending: ids("queue_pending")? })
    }

    pub fn len(&self) -> usize {
        self.running.len().saturating_add(self.pending.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn contains(&self, prompt_id: &str) -> bool {
        self.running.iter().chain(&self.pending).any(|p| p == prompt_id)
    }
}

/// A finished (or failed) prompt from `/history/{prompt_id}`; the fallback when WebSocket
/// messages were missed, e.g. after a reconnect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub prompt_id: String,
    pub completed: bool,
    /// `success` or `error` as the server reports it.
    pub status: String,
    /// The prompt was interrupted (the server reports that as an error too).
    pub interrupted: bool,
    /// Output files by node, in numeric node order.
    pub outputs: Vec<(String, Vec<FileRef>)>,
    /// The error message when the prompt failed.
    pub error: Option<String>,
    /// The node that failed, and its class.
    pub error_node: Option<(String, String)>,
}

impl HistoryEntry {
    /// Reads `/history/{prompt_id}`. `Ok(None)` means the server has no record yet (still queued
    /// or running): ComfyUI then sends an object without that prompt. Every entry it sends has its
    /// `outputs`, so an answer holding anything else (an error page's JSON) says nothing about it.
    pub fn parse(bytes: &[u8], prompt_id: &str) -> Result<Option<Self>, ComfyError> {
        let v: Value = crate::error::parse_json("/history", bytes, MAX_HISTORY_BYTES)?;
        let entries = v
            .as_object()
            .filter(|entries| entries.values().all(|entry| entry.get("outputs").is_some()))
            .ok_or_else(|| ComfyError::Malformed { what: "/history", message: "not a list of finished prompts".into() })?;
        let Some(entry) = entries.get(prompt_id) else { return Ok(None) };
        let status = entry.get("status");
        let mut budget = crate::progress_bounds::FileBudget::default();
        budget.charge(prompt_id.len().saturating_add(256))?;
        let mut outputs = Vec::new();
        if let Some(nodes) = entry.get("outputs").and_then(Value::as_object) {
            if nodes.len() > crate::MAX_PROGRESS_NODES {
                return Err(crate::progress_bounds::exceeded());
            }
            budget.scan(nodes.len())?;
            for (node, out) in nodes {
                budget.charge(node.len().saturating_add(128))?;
                let files = crate::ws::files_in_with(out, &mut budget)?;
                outputs.push((node.clone(), files));
            }
        }
        outputs.sort_by(|a, b| crate::workflow::id_order(&a.0, &b.0));
        let messages = status.and_then(|s| s.get("messages")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        budget.scan(messages.len())?;
        let message = |kind: &str| messages.iter().find(|m| m.get(0).and_then(Value::as_str) == Some(kind)).and_then(|m| m.get(1));
        let failure = message("execution_error");
        let error = failure.and_then(|d| d.get("exception_message")).and_then(Value::as_str).map(str::trim);
        let status_text = status.and_then(|s| s.get("status_str")).and_then(Value::as_str).unwrap_or_default();
        budget.charge(status_text.len())?;
        if let Some(error) = error {
            budget.charge(error.len().saturating_add(128))?;
        }
        fn text<'a>(d: &'a Value, k: &str) -> Option<std::borrow::Cow<'a, str>> {
            d.get(k).and_then(|value| match value {
                Value::String(text) => Some(std::borrow::Cow::Borrowed(text.as_str())),
                Value::Number(number) => number.as_u64().map(|n| std::borrow::Cow::Owned(n.to_string())),
                _ => None,
            })
        }
        let error_node = failure.and_then(|d| Some((text(d, "node_id")?, text(d, "node_type").unwrap_or_default())));
        if let Some((node, kind)) = &error_node {
            budget.charge(crate::progress_bounds::sum(&[128, node.len(), kind.len()]))?;
        }
        let interrupted = message("execution_interrupted").is_some();
        Ok(Some(Self {
            prompt_id: prompt_id.to_owned(),
            completed: status.and_then(|s| s.get("completed")).and_then(Value::as_bool).unwrap_or(false),
            status: status_text.to_owned(),
            interrupted,
            outputs,
            error: error.map(str::to_owned),
            error_node: error_node.map(|(node, kind)| (node.into_owned(), kind.into_owned())),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_stats() {
        let s = SystemStats::parse(
            br#"{"system":{"os":"posix","ram_total":68719476736,"ram_free":34359738368,"comfyui_version":"0.3.40","python_version":"3.12.3","embedded_python":false},
                 "devices":[{"name":"cuda:0 NVIDIA GeForce RTX 4090 : cudaMallocAsync","type":"cuda","index":0,"vram_total":25757220864,"vram_free":18200000000}]}"#,
        )
        .unwrap();
        assert_eq!(s.os, "posix");
        assert_eq!(s.comfyui_version.as_deref(), Some("0.3.40"));
        assert_eq!(s.devices[0].kind, "cuda");
        assert_eq!(s.summary(), "cuda:0 NVIDIA GeForce RTX 4090 : cudaMallocAsync · 18.2 / 25.8 GB free");
        assert_eq!(SystemStats::parse(br#"{"system":{}}"#).unwrap().summary(), "no device reported");
        assert!(SystemStats::parse(b"{}").is_err());
        assert!(SystemStats::parse(b"<html>").is_err());
    }

    #[test]
    fn queue() {
        let q = QueueState::parse(br#"{"queue_running":[[3,"a",{},{},["9"]]],"queue_pending":[[4,"b",{},{},[]],[5,"c"],[6],"junk"]}"#).unwrap();
        assert_eq!(q.running, ["a"]);
        assert_eq!(q.pending, ["b", "c"]);
        assert_eq!(q.len(), 3);
        assert!(q.contains("c") && !q.contains("z"));
        assert!(QueueState::parse(br#"{"queue_running":[],"queue_pending":[]}"#).unwrap().is_empty());
        for page in [r#"{}"#, r#"{"error":"no tunnel here"}"#, r#"{"queue_running":[]}"#, r#"{"queue_running":[],"queue_pending":{}}"#, "[]", "<html>"] {
            assert!(matches!(QueueState::parse(page.as_bytes()), Err(ComfyError::Malformed { .. })), "not a queue, so not an empty one: {page}");
        }
    }

    #[test]
    fn history() {
        let body = br#"{"p1":{"prompt":[1,"p1",{},{},["9"]],
            "outputs":{"9":{"images":[{"filename":"NodeCraft_00001_.png","subfolder":"","type":"output"}]},"12":{"gifs":[{"filename":"clip.mp4","subfolder":"video","type":"output","format":"video/h264-mp4"}]}},
            "status":{"status_str":"success","completed":true,"messages":[["execution_start",{"prompt_id":"p1"}]]}}}"#;
        let h = HistoryEntry::parse(body, "p1").unwrap().unwrap();
        assert!(h.completed);
        assert_eq!(h.status, "success");
        assert_eq!(h.outputs.iter().map(|(n, f)| (n.as_str(), f.len())).collect::<Vec<_>>(), [("9", 1), ("12", 1)]);
        assert_eq!(h.outputs[1].1[0].subfolder, "video");
        assert!(HistoryEntry::parse(body, "other").unwrap().is_none());

        let failed = br#"{"p2":{"outputs":{},"status":{"status_str":"error","completed":false,
            "messages":[["execution_error",{"prompt_id":"p2","node_id":"3","exception_message":"CUDA out of memory\n"}]]}}}"#;
        let h = HistoryEntry::parse(failed, "p2").unwrap().unwrap();
        assert!(!h.completed);
        assert_eq!(h.error.as_deref(), Some("CUDA out of memory"));
        assert_eq!(h.error_node, Some(("3".into(), String::new())));
        assert!(!h.interrupted);
        let stopped = br#"{"p3":{"outputs":{},"status":{"status_str":"error","completed":false,"messages":[["execution_interrupted",{"prompt_id":"p3","node_id":"3","node_type":"KSampler"}]]}}}"#;
        assert!(HistoryEntry::parse(stopped, "p3").unwrap().unwrap().interrupted);
        assert!(HistoryEntry::parse(b"{}", "p").unwrap().is_none());
        for page in [r#"{"error":"no tunnel here"}"#, r#"{"error":{"outputs_url":1}}"#, r#"{"p":null}"#, "[1]", "[]", "null", "<html>"] {
            assert!(matches!(HistoryEntry::parse(page.as_bytes(), "p"), Err(ComfyError::Malformed { .. })), "it doesn't say that p isn't there: {page}");
        }
        assert!(HistoryEntry::parse(br#"{"p":{"outputs":5,"status":[]}}"#, "p").unwrap().is_some());
    }
    #[test]
    fn history_shares_file_and_metadata_budgets_across_node_outputs() {
        let files = vec![serde_json::json!({"filename":"a.png"}); crate::MAX_OUTPUT_FILES / 2 + 1];
        let body = serde_json::to_vec(&serde_json::json!({"p":{"outputs":{"1":{"images":files},"2":{"images":files}}}})).unwrap();
        assert!(matches!(HistoryEntry::parse(&body, "p"), Err(ComfyError::OverLimit(_))));
        let body = serde_json::to_vec(
            &serde_json::json!({"p":{"outputs":{},"status":{"messages":[["execution_error",{"exception_message":"x".repeat(crate::MAX_RETAINED_METADATA_BYTES)}]]}}}),
        )
        .unwrap();
        assert!(matches!(HistoryEntry::parse(&body, "p"), Err(ComfyError::OverLimit(_))));
    }
}
