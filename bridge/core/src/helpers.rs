//! Confirmed helpers of one turn. No helper becomes an addressable card.
//! The wire carries short labels, never tool inputs, reports or child thread IDs.
use serde_json::{json, Value};
use std::collections::BTreeMap;
use unimatrix_protocol::Harness;

#[derive(Default, Debug)]
pub struct Tracker {
    active: BTreeMap<String, String>,
    background: Vec<String>,
    pending: BTreeMap<String, (String, Value)>,
    pub waiting: bool,
}

impl Tracker {
    pub fn observe(
        &mut self,
        events: &tokio::sync::mpsc::UnboundedSender<crate::agent::Event>,
        change: impl FnOnce(&mut Self),
    ) {
        let before = self.list();
        let waiting = self.waiting;
        change(self);
        let after = self.list();
        if before != after || (waiting != self.waiting && !after.is_empty()) {
            let _ = events.send(crate::agent::Event::Helpers(after, self.waiting));
        }
    }
    pub fn list(&self) -> Vec<(String, String)> {
        self.active
            .iter()
            .map(|(id, task)| (id.clone(), task.clone()))
            .collect()
    }
    fn start(&mut self, id: &str, task: &str) {
        if id.is_empty() || id.len() > 256 {
            return;
        }
        let label = if task.trim().is_empty() {
            "Subagent"
        } else {
            task
        };
        self.active.insert(
            id.to_owned(),
            if label.len() > 2048 {
                "Subagent".to_owned()
            } else {
                label.to_owned()
            },
        );
    }
    fn finish(&mut self, id: &str) {
        self.active.remove(id);
        if self.active.is_empty() {
            self.waiting = false;
        }
    }
    pub fn claude(&mut self, v: &Value) {
        if v["isSidechain"] == true || v["parent_tool_use_id"].is_string() {
            return;
        }
        if v["type"] == "system" && v["subtype"] == "background_tasks_changed" {
            let running: Vec<(&str, &str)> = v["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|task| task["task_type"] == "local_agent" && task["ambient"] != true)
                .filter_map(|task| Some((task["task_id"].as_str()?, task["description"].as_str().unwrap_or_default())))
                .collect();
            // Only those no longer listed have finished, so a pause still waits for the others.
            for id in std::mem::take(&mut self.background) {
                if !running.iter().any(|(still, _)| *still == id) {
                    self.finish(&id);
                }
            }
            for (id, task) in running {
                self.start(id, task);
                self.background.push(id.to_owned());
            }
        }
        if v["type"] == "user" && v["toolUseResult"]["status"] == "async_launched" {
            let result = &v["toolUseResult"];
            if let Some(id) = result["agentId"].as_str() {
                self.start(id, result["description"].as_str().unwrap_or("Subagent"));
            }
        }
        if v["type"] == "user" {
            if let Some(text) = v["message"]["content"]
                .as_str()
                .filter(|s| s.trim_start().starts_with("<task-notification>"))
            {
                if let Some((_, tail)) = text.split_once("<task-id>") {
                    if let Some((id, _)) = tail.split_once("</task-id>") {
                        self.finish(id);
                    }
                }
            }
        }
        if v["type"] == "system" && v["subtype"] == "task_notification" {
            if let Some(id) = v["task_id"].as_str() {
                self.finish(id);
            }
        }
        for part in v["message"]["content"].as_array().into_iter().flatten() {
            if v["type"] == "assistant"
                && part["type"] == "tool_use"
                && matches!(part["name"].as_str(), Some("Task" | "Agent"))
                && part["input"]["run_in_background"] != true
            {
                if let Some(id) = part["id"].as_str() {
                    self.start(
                        id,
                        part["input"]["description"].as_str().unwrap_or_default(),
                    );
                }
            }
            if v["type"] == "user" && part["type"] == "tool_result" {
                if let Some(id) = part["tool_use_id"].as_str() {
                    self.finish(id);
                }
            }
        }
    }
    pub fn codex(&mut self, item: &Value, done: bool) {
        if item["type"] == "subAgentActivity" {
            let Some(id) = item["agentThreadId"].as_str() else {
                return;
            };
            match item["kind"].as_str() {
                Some("started") => self.start(id, &task_name(&item["agentPath"])),
                Some("completed" | "interrupted") => self.finish(id),
                _ => {}
            }
        }
        if item["type"] != "collabAgentToolCall" {
            return;
        }
        if item["tool"] == "wait" {
            self.waiting = !done;
        }
        if done && item["status"] == "completed" {
            for id in item["receiverThreadIds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                match item["tool"].as_str() {
                    Some("spawnAgent" | "resumeAgent" | "followupTask")
                        if !self.active.contains_key(id) =>
                    {
                        self.start(id, "Subagent")
                    }
                    Some("closeAgent" | "interruptAgent") => self.finish(id),
                    _ => {}
                }
            }
        }
        for (id, state) in item["agentsStates"].as_object().into_iter().flatten() {
            match state["status"].as_str() {
                Some("pendingInit" | "running") if !self.active.contains_key(id) => {
                    self.start(id, "Subagent")
                }
                Some("interrupted" | "completed" | "errored" | "shutdown" | "notFound") => {
                    self.finish(id)
                }
                _ => {}
            }
        }
    }
    pub fn gemini(&mut self, id: &str, name: &str, input: &Value, done: bool) {
        if done {
            self.finish(id);
        } else if matches!(name, "invoke_subagent" | "browser_subagent") {
            self.start(
                id,
                input["Role"]
                    .as_str()
                    .or_else(|| input["TaskDescription"].as_str())
                    .unwrap_or("Subagent"),
            );
        }
    }
    pub fn terminal(&mut self, harness: Harness, v: &Value) {
        match harness {
            Harness::Claude => self.claude(v),
            Harness::Agy => {
                if v["type"] == "PLANNER_RESPONSE" {
                    // A subsequent planner response follows the preceding set of calls.
                    self.active.clear();
                    for c in v["tool_calls"].as_array().into_iter().flatten() {
                        if let (Some(id), Some(name)) = (c["id"].as_str(), c["name"].as_str()) {
                            self.gemini(id, name, &crate::steps::agy_arguments(&c["args"]), false);
                        }
                    }
                } else if let Some(id) = v["tool_call_id"].as_str() {
                    self.finish(id);
                }
            }
            Harness::Codex => self.codex_line(&v["payload"]),
        }
    }
    fn codex_line(&mut self, p: &Value) {
        let key = p["call_id"].as_str().unwrap_or("");
        match p["type"].as_str() {
            Some("function_call") if !key.is_empty() => {
                let name = p["name"].as_str().unwrap_or("");
                if !matches!(
                    name,
                    "spawn_agent"
                        | "wait_agent"
                        | "close_agent"
                        | "interrupt_agent"
                        | "followup_task"
                        | "wait"
                ) {
                    return;
                }
                let Ok(args) = serde_json::from_str::<Value>(p["arguments"].as_str().unwrap_or(""))
                else {
                    return;
                };
                if name == "wait" && !args["ids"].is_array() {
                    return;
                }
                self.waiting = matches!(name, "wait" | "wait_agent");
                let target = args["target"].as_str().or_else(|| args["id"].as_str());
                let fields = json!({"task_name":args["task_name"],"target":target});
                self.pending
                    .insert(key.to_owned(), (name.to_owned(), fields));
            }
            Some("function_call_output") => {
                let Some((name, args)) = self.pending.remove(key) else {
                    return;
                };
                if matches!(name.as_str(), "wait" | "wait_agent") {
                    self.waiting = false;
                }
                let Ok(out) = serde_json::from_str::<Value>(p["output"].as_str().unwrap_or(""))
                else {
                    return;
                };
                if !out["error"].is_null() {
                    return;
                }
                match name.as_str() {
                    "spawn_agent" => {
                        if let Some(id) = out["agent_id"]
                            .as_str()
                            .or_else(|| out["task_name"].as_str())
                        {
                            self.start(
                                id,
                                &task_name(
                                    args.get("task_name")
                                        .filter(|x| x.is_string())
                                        .unwrap_or(&out["nickname"]),
                                ),
                            );
                        }
                    }
                    "interrupt_agent" | "close_agent" => {
                        if let Some(id) = args["target"].as_str() {
                            self.finish(&self.resolve(id));
                        }
                    }
                    "followup_task" => {
                        if let Some(id) = args["target"].as_str() {
                            self.start(&self.resolve(id), &task_name(&args["target"]));
                        }
                    }
                    _ => {
                        for (id, status) in out["status"].as_object().into_iter().flatten() {
                            if ["completed", "errored", "interrupted", "shutdown"]
                                .iter()
                                .any(|k| status.get(k).is_some() || status == k)
                            {
                                self.finish(id);
                            }
                        }
                    }
                }
            }
            Some("message") if p["role"] == "user" => {
                for part in p["content"].as_array().into_iter().flatten() {
                    let text = part["text"].as_str().unwrap_or("").trim();
                    if let Some(raw) = text
                        .strip_prefix("<subagent_notification>")
                        .and_then(|s| s.strip_suffix("</subagent_notification>"))
                    {
                        if let Ok(msg) = serde_json::from_str::<Value>(raw) {
                            if let Some(id) = msg["agent_id"].as_str() {
                                if ["completed", "errored", "interrupted", "shutdown"]
                                    .iter()
                                    .any(|k| msg["status"].get(k).is_some())
                                {
                                    self.finish(id);
                                }
                            }
                        }
                    }
                }
            }
            Some("message") if p["role"] == "developer" => {
                for part in p["content"].as_array().into_iter().flatten() {
                    let text = part["text"].as_str().unwrap_or("");
                    if text
                        .lines()
                        .any(|line| line.trim() == "Message Type: FINAL_ANSWER")
                    {
                        if let Some(id) = text
                            .lines()
                            .find_map(|line| line.trim().strip_prefix("Sender: "))
                        {
                            self.finish(&self.resolve(id.trim()));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn resolve(&self, id: &str) -> String {
        self.active
            .keys()
            .find(|k| k.as_str() == id || k.rsplit('/').next() == Some(id))
            .cloned()
            .unwrap_or_else(|| id.to_owned())
    }
}
fn task_name(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .replace('_', " ")
}

pub fn attach(
    item: &mut Value,
    helpers: &[(String, String)],
    efforts: &crate::sessions::effort::HelperLevels,
    waiting: bool,
    folder: &str,
    hide: impl Fn(&str) -> String,
) {
    if helpers.is_empty() || item["working"] != true {
        return;
    }
    item["helpers"] = Value::Array(helpers.iter().map(|(id, task)| {
        use std::hash::{Hash, Hasher};
        let mut key = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut key);
        let mut helper = json!({ "id": format!("{:016x}", key.finish()), "task": crate::steps::tidy(&hide(task), folder) });
        if let Some(Some(level)) = efforts.get(id) {
            helper["effort"] = json!(hide(level));
        }
        helper
    }).collect());
    if waiting {
        item["waiting_for_helpers"] = json!(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_confirmed_helpers_are_attached_and_hidden_text_stays_hidden() {
        let mut h = Tracker::default();
        let mut item = json!({"working":true,"steps":[]});
        attach(&mut item, &[], &Default::default(), false, "", |t| t.to_owned());
        assert_eq!(item, json!({"working":true,"steps":[]}));
        h.claude(
            &json!({"type":"system","subtype":"background_tasks_changed","tasks":[
                {"task_type":"local_bash","task_id":"b"},
                {"task_type":"local_agent","task_id":"a","description":"Read private"},
                {"task_type":"local_agent","task_id":"m","ambient":true}
            ]}),
        );
        attach(&mut item, &h.list(), &Default::default(), true, "", |text| {
            text.replace("private", "hidden")
        });
        assert_eq!(item["helpers"].as_array().unwrap().len(), 1);
        assert_eq!(item["helpers"][0]["task"], "Read hidden");
        assert_ne!(item["helpers"][0]["id"], "a");
        h.claude(&json!({"type":"system","subtype":"task_notification","task_id":"a"}));
        assert!(h.list().is_empty());
    }
    #[test]
    fn codex_waits_and_finishes_independently() {
        let mut h = Tracker::default();
        for id in ["one", "two"] {
            h.codex(&json!({"type":"subAgentActivity","agentThreadId":id,"kind":"started","agentPath":"/root/check_ui"}),false);
            h.codex(&json!({"type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","receiverThreadIds":[id]}),true);
        }
        assert_eq!(h.list().len(), 2);
        h.codex(&json!({"type":"collabAgentToolCall","tool":"wait"}), false);
        assert!(h.waiting);
        h.codex(&json!({"type":"collabAgentToolCall","tool":"wait","agentsStates":{"two":{"status":"completed"}}}),true);
        assert!(!h.waiting);
        assert_eq!(h.list(), vec![("one".into(), "check ui".into())]);
        h.codex(
            &json!({"type":"subAgentActivity","agentThreadId":"one","kind":"interrupted"}),
            true,
        );
        assert!(h.list().is_empty());
    }
    #[test]
    fn terminal_spawn_needs_a_result_and_final_answer_removes_it() {
        let mut h = Tracker::default();
        h.codex_line(&json!({"type":"function_call","call_id":"c","name":"spawn_agent","arguments":json!({"task_name":"read_ui"}).to_string()}));
        assert!(h.list().is_empty());
        h.codex_line(&json!({"type":"function_call_output","call_id":"c","output":json!({"task_name":"/root/read_ui"}).to_string()}));
        assert_eq!(h.list().len(), 1);
        h.codex_line(&json!({"type":"message","role":"developer","content":[{"text":"Message Type: FINAL_ANSWER\nSender: /root/read_ui\nPayload: done"}]}));
        assert!(h.list().is_empty());
    }
    #[test]
    fn gemini_definitions_do_not_count_as_calls() {
        let mut h = Tracker::default();
        h.gemini("a", "define_subagent", &json!({}), false);
        h.gemini("b", "invoke_subagent", &json!({"Role":"Review"}), false);
        assert_eq!(h.list(), vec![("b".into(), "Review".into())]);
        h.gemini("b", "", &Value::Null, true);
        assert!(h.list().is_empty());
    }
}
