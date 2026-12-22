//! The chat sidebar: the person describes an interface and the agent builds it on the canvas.
//! Laid out as the conversation, then a composer with attachments (+), skills (/), parallel agents
//! (⚡ Nx), "Keep exploring" (⊞ Nx) and the model picker with effort and image model. Settings holds only providers, keys and the theme.
//! Also the glue that runs tool calls, starts agents and places finished images on the interface
//! thread.

use crate::ai::{
    self, AgentMsg, Attachment, ChatItem, ToolState, ClaudeVia, Cook, IterateMode, Job, ParallelMode, Provider, CLAUDE_EFFORTS, GPT_EFFORTS, GPT_MODELS, IMAGE_MODELS,
    MAX_PARALLEL, MAX_VARIANTS,
};
use crate::app::App;
use crate::doc;
use crate::prompt_ui::{self as pu, Icon};
use crate::tools::ImageJob;
use eframe::egui::{self, vec2, Color32, PopupCloseBehavior, RectAlign, RichText, Stroke};

/// Plume's own example requests for the empty chat.
const SUGGESTIONS: [&str; 6] = [
    "Design a calm meditation app home screen with a daily session card",
    "A landing page for a neighbourhood bakery that takes pre-orders",
    "An analytics dashboard for a small online shop: sales, orders, top products",
    "A booking flow for a climbing gym, phone size, three screens",
    "A pitch deck cover and two slides for a solar-panel startup",
    "A settings page for a team chat app with profile, notifications and billing",
];

const RED: Color32 = Color32::from_rgb(0xd9, 0x4a, 0x38);
const AMBER: Color32 = Color32::from_rgb(0xd9, 0x8a, 0x10);
/// How many send_prompt requests are remembered for get_prompt_status (older ended ones go).
/// The most selected layers sent (and shown) with one message.
pub const MAX_SENT_NODES: usize = 50;

const MAX_PROMPT_RUNS: usize = 50;

const INDIGO: Color32 = Color32::from_rgb(0x63, 0x66, 0xf1);

impl App {
    /// Start the bridge `plume --mcp` talks to (once).
    pub fn ensure_bridge(&mut self, ctx: &egui::Context) {
        if self.ai.bridge.is_none() {
            // A screenshot run gets its own socket so it never takes over from an open Plume.
            let app = if self.screenshot_path.is_none() { crate::mcp::DEFAULT_APP.to_string() } else { format!("screenshot-{}", std::process::id()) };
            self.ai.bridge = crate::mcp::start_bridge(self.ai.mcp_tx.clone(), ctx.clone(), &app);
        }
    }

    /// Run waiting tool calls, show agent messages, place finished images and start the next
    /// "Keep exploring" variation.
    pub fn pump_ai(&mut self, ctx: &egui::Context) {
        let now = App::now(ctx);
        let mut changed = false;
        #[cfg(not(target_arch = "wasm32"))]
        self.ai.claude_models.refresh(&self.ai.settings, ctx);
        // Messages first, so a streamed tool's preview exists before its real call replaces it.
        let mut finished_group = false;
        while let Ok(m) = self.ai.msg_rx.try_recv() {
            match m {
                AgentMsg::Item(who, i) => self.ai.push(who, i),
                AgentMsg::History(h) => self.ai.history = h,
                AgentMsg::Session(s) => self.ai.session = Some(s),
                AgentMsg::Response(r) => self.ai.response = Some(r),
                AgentMsg::Text { who, key, delta } => self.ai.stream(who, key, &delta, false),
                AgentMsg::Thinking { who, key, delta } => self.ai.stream(who, key, &delta, true),
                AgentMsg::ToolStart { who, id, label } => {
                    self.ai.items.push(ai::Entry { who, key: Some(id), item: ChatItem::Tool { text: label, state: ToolState::Running } });
                }
                AgentMsg::ToolInput { who, id, name, delta } => match self.ai.live.iter_mut().find(|l| l.id == id) {
                    Some(l) => {
                        if !l.taken {
                            l.json.push_str(&delta);
                            l.dirty = true;
                        }
                    }
                    None => self.ai.live.push(ai::LiveTool { owner: who, id, name, json: delta, dirty: true, ..Default::default() }),
                },
                AgentMsg::ToolEnd { who, id, label, ok } => {
                    self.ai.tool_end(&who, &id, label, ok);
                    if ok.is_some() {
                        self.drop_live(Some(&id), &who);
                    }
                }
                AgentMsg::Finished { who, ok } => {
                    self.ai.running = self.ai.running.saturating_sub(1);
                    let key = who.clone().unwrap_or_else(|| "main".into());
                    self.ai.active.remove(&key);
                    self.agent_finished(&key, now);
                    self.ai.settle(&who, ok);
                    self.drop_live(None, &who);
                    if who.is_none() && !ok {
                        self.ai.cook = None;
                    }
                    if who.is_none() {
                        let route = self.ai.route;
                        if let Some(p) = self.ai.prompts.iter_mut().rev().find(|p| p.route == route && p.ended.is_none()) {
                            p.main_ok = Some(ok);
                        }
                    }
                    finished_group |= self.ai.running == 0;
                }
            }
            changed = true;
        }
        self.refresh_live(now);
        while let Ok(call) = self.ai.tool_rx.try_recv() {
            // An outside agent that introduced itself is named once.
            if let Some(agent) = &call.agent {
                if self.ai.last_agent.as_ref() != Some(agent) && !self.ai.running() {
                    self.ai.last_agent = Some(agent.clone());
                    self.notify(ctx, &format!("{agent} is working on the design"));
                }
            }
            let mut input = self.finish_live(&call);
            // An outside agent handing a request to Plume's own agent (or waiting for its answer).
            if crate::tools::OUTSIDE_ONLY.contains(&call.name.as_str()) {
                self.prompt_call(ctx, call, &input, now);
                changed = true;
                continue;
            }
            let note = crate::tools::take_note(&mut input);
            // A picture (view_nodes as png/jpeg) is taken from the canvas a few frames later; the
            // agent's answer waits for it.
            if call.name == "view_nodes" && crate::tools::view_format(&input).1 {
                let agent = self.agent_key(&call);
                if self.in_background {
                    self.log_outside_step(&call, note, &input, false);
                    let _ = call.reply.send(Err("this design's tab isn't on screen, so it can't be photographed now; use format svg or html, or ask the person to open its tab".into()));
                    changed = true;
                    continue;
                }
                let ids = crate::tools::view_ids(&input);
                if let Some(bad) = ids.iter().find(|i| self.doc.node_by_id(i).is_none() && self.rnode_path(i).is_none()) {
                    self.log_outside_step(&call, note, &input, false);
                    let _ = call.reply.send(Err(format!("no node with id {bad}")));
                    changed = true;
                    continue;
                }
                self.log_outside_step(&call, note, &input, true);
                self.show_agent_action(&agent, &call.name, &input, &Ok(serde_json::Value::Null), now);
                let jpeg = crate::tools::view_format(&input).0 == "jpeg";
                self.view_queue.push_back(crate::app::ViewJob { ids, jpeg, route: self.ai.route, reply: call.reply });
                changed = true;
                continue;
            }
            let r = self.run_tool(&call.name, &input, now);
            self.log_outside_step(&call, note, &input, r.is_ok());
            let agent = self.agent_key(&call);
            self.show_agent_action(&agent, &call.name, &input, &r, now);
            let _ = call.reply.send(r);
            changed = true;
        }
        if finished_group {
            self.next_variation(ctx);
        }
        changed |= self.tick_prompts(now);
        while let Ok(done) = self.ai.img_rx.try_recv() {
            self.ai.pending_images = self.ai.pending_images.saturating_sub(1);
            self.resolve_image(&done.placeholder, &done.result);
            if let Err(e) = &done.result {
                self.ai.push(None, ChatItem::Error(format!("Image generation failed: {e}")));
                self.notify(ctx, "Image generation failed");
            }
            changed = true;
        }
        if changed {
            ctx.request_repaint();
        }
        if self.ai.running() || self.ai.pending_images > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    pub fn start_image_job(&mut self, job: ImageJob) {
        let settings = self.ai.settings.clone();
        let doc_dir = self.doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let tx = self.ai.img_tx.clone();
        let ctx = self.egui_ctx.clone();
        self.ai.pending_images += 1;
        std::thread::spawn(move || {
            let result = ai::generate_image(&settings, &job.prompt, job.aspect).and_then(|bytes| {
                let ext = if bytes.starts_with(&[0xff, 0xd8]) { "jpg" } else if bytes.starts_with(b"RIFF") { "webp" } else { "png" };
                let id = job.placeholder.trim_start_matches(crate::tools::PENDING_PREFIX);
                let (path, url) = ai::image_target(doc_dir, &format!("generated-{id}.{ext}"));
                if let Some(d) = path.parent() {
                    std::fs::create_dir_all(d).map_err(|e| format!("Couldn't make {}: {e}", d.display()))?;
                }
                std::fs::write(&path, &bytes).map_err(|e| format!("Couldn't save {}: {e}", path.display()))?;
                Ok(url)
            });
            let _ = tx.send(ai::ImageDone { placeholder: job.placeholder, result });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    /// One line about the selection, given to the AI with the message.
    pub fn selection_context(&self) -> String {
        let picked = self.selected_for_chat();
        if picked.is_empty() {
            return String::new();
        }
        let names: Vec<String> = picked
            .iter()
            .filter_map(|(id, _)| self.doc.node_by_id(id).map(|n| format!("{} \"{}\" (id {id})", doc::node_type(n), doc::display_name(n))))
            .collect();
        let more = self.selection.len().saturating_sub(picked.len());
        let tail = if more > 0 { format!(" and {more} more (read them with get_app_state)") } else { String::new() };
        format!("Selected on the canvas: {}{tail}", names.join(", "))
    }

    /// The selected layers that go with a message: `(id, name)`, at most `MAX_SENT_NODES`.
    pub fn selected_for_chat(&self) -> Vec<(String, String)> {
        self.selection
            .iter()
            .filter_map(|id| self.doc.node_by_id(id).map(|n| (id.clone(), doc::display_name(n))))
            .take(MAX_SENT_NODES)
            .collect()
    }

    /// The editor state given with every request (the `get_app_state` result appended to the
    /// prompt), so the agent can start designing at once.
    fn state_note(&mut self) -> String {
        if let Some(ctx) = self.egui_ctx.clone() {
            self.ensure_tree(&ctx);
        }
        let state = serde_json::to_string_pretty(&self.app_state()).unwrap_or_default();
        format!("\n\nThe editor's state, read with get_app_state just before this message (no need to call it again unless the document changes):\n```json\n{state}\n```")
    }

    /// Send the composer's message: build the prompt, then start the main agent, or several for
    /// parallel agents.
    pub fn send_chat(&mut self, ctx: &egui::Context, text: String) {
        let text = text.trim().to_string();
        if self.ai.running() || text.is_empty() {
            return;
        }
        if let Some(c) = self.client.as_mut() {
            // In a browser client the agents are the desktop's: it gets the message with what
            // goes with it (the skills picked, the files to attach from its disk, the layers
            // selected here) and the chat it sends back shows the rest.
            let files: Vec<String> = std::mem::take(&mut self.ai.attachments).iter().map(|a| a.path.display().to_string()).collect();
            return c.ask(serde_json::json!({"cmd": "chat.send", "text": text, "skills": std::mem::take(&mut self.ai.skills), "files": files, "ids": self.selection}));
        }
        let skills: Vec<crate::skills::Skill> = self.ai.skills.iter().filter_map(|s| crate::skills::find(s)).collect();
        let attachments = std::mem::take(&mut self.ai.attachments);
        self.ai.skills.clear();
        let mut shown = text.clone();
        for s in &skills {
            shown.push_str(&format!("\n/{}", s.name));
        }
        for a in &attachments {
            shown.push_str(&format!("\n📎 {}", a.name));
        }
        self.ai.push(None, ChatItem::User(shown));
        let picked = self.selected_for_chat();
        if !picked.is_empty() {
            self.ai.push(None, ChatItem::Nodes(picked));
        }
        if let Some(why) = self.ai.settings.not_ready() {
            self.ai.push(None, ChatItem::Error(why));
            return;
        }
        self.ensure_bridge(ctx);
        self.ai.begin_request();
        // The skills the agent starts with: Plume's design guide always, plus the ones picked with /.
        self.ai.push(None, ChatItem::Tool { text: "Skill · Plume design guide".into(), state: ToolState::Ok });
        for s in &skills {
            self.ai.push(None, ChatItem::Tool { text: format!("Skill · {}", s.name), state: ToolState::Ok });
        }

        let mut base = text;
        let sel = self.selection_context();
        if !sel.is_empty() {
            base.push_str(&format!("\n\n({sel})"));
        }
        for s in &skills {
            base.push_str(&format!("\n\n<skill name=\"{}\">\n{}\n</skill>", s.name, s.body));
        }
        let images: Vec<Attachment> = attachments.iter().filter(|a| a.image.is_some()).cloned().collect();
        for a in &attachments {
            match (&a.text, &a.image) {
                (Some(t), _) => base.push_str(&format!("\n\n<attached_file name=\"{}\">\n{}\n</attached_file>", a.name, t)),
                // Claude Code reads pictures from disk; the API agents get them inline.
                (None, Some(_)) if self.ai.settings.route() == "Claude Code" => base.push_str(&format!("\n\nAttached picture: {} (read it with the Read tool).", a.path.display())),
                _ => {}
            }
        }
        let s = &self.ai.settings;
        self.ai.cook = (s.variants > 1).then_some(Cook { mode: s.iterate_mode, total: s.variants, done: 1 });
        let n = s.parallel.clamp(1, MAX_PARALLEL);
        let mode = s.parallel_mode;
        let state = self.state_note();
        self.ai.spawn_budget = 0;
        if n > 1 && mode == ParallelMode::SideBySide {
            for k in 1..=n {
                let prompt = format!(
                    "{base}\n\nYou are designer {k} of {n} working side by side on this same request. Make your own complete take on it as a new top-level frame \
(insert it at the top level without x and y so it lands in free space) and add \" · Take {k}\" to its name. Leave the other designers' frames alone.{state}"
                );
                let who = (k > 1).then(|| format!("Designer {k}"));
                self.ai.start(ctx, Job { who, prompt, images: images.clone(), spawn: false, subagent: false });
            }
        } else if n > 1 {
            self.ai.spawn_budget = (n - 1) as usize;
            let prompt = format!(
                "Split the following request into parallel parts where that helps: with spawn_agents, start at most {} more designer agents, each with a \
self-contained part (one screen or one section each, with the style, sizes and placement to follow so the parts fit together). Keep the last part for \
yourself and design it after calling spawn_agents.\n\n{base}{state}",
                n - 1
            );
            self.ai.start(ctx, Job { who: None, prompt, images, spawn: true, subagent: false });
        } else {
            self.ai.start(ctx, Job { who: None, prompt: format!("{base}{state}"), images, spawn: false, subagent: false });
        }
    }

    /// send_prompt / get_prompt_status from an agent outside Plume.
    fn prompt_call(&mut self, ctx: &egui::Context, call: ai::ToolCall, input: &serde_json::Value, now: f64) {
        // Plume's own agents (a Claude Code run tags its calls with its tab, API agents with
        // their streamed tool id) would be handing work to themselves.
        if call.route.is_some() || call.preview.is_some() {
            let _ = call.reply.send(Err("send_prompt and get_prompt_status are for agents outside Plume".into()));
            return;
        }
        if call.name == "send_prompt" {
            let r = self.send_prompt(ctx, &call, input);
            let _ = call.reply.send(r);
            return;
        }
        let id = input.get("prompt_id").and_then(|p| p.as_str()).unwrap_or("").trim().to_string();
        if id.is_empty() {
            let _ = call.reply.send(Err("`prompt_id` is missing: use the one send_prompt returned".into()));
            return;
        }
        self.tick_prompts(now);
        let Some(run) = self.ai.prompts.iter().find(|p| p.id == id) else {
            let _ = call.reply.send(Err(format!("no prompt with id {id} (ids come from send_prompt in this Plume window)")));
            return;
        };
        let wait = input.get("wait_seconds").and_then(|w| w.as_f64()).unwrap_or(0.0).clamp(0.0, crate::tools::MAX_PROMPT_WAIT);
        if run.ended.is_none() && wait > 0.0 {
            self.ai.prompt_waits.push(ai::PromptWait { id, reply: call.reply, until: now + wait });
        } else {
            let _ = call.reply.send(Ok(run.status.clone()));
        }
    }

    /// Put an outside agent's prompt into the open tab's chat and start Plume's agent on it.
    fn send_prompt(&mut self, ctx: &egui::Context, call: &ai::ToolCall, input: &serde_json::Value) -> Result<serde_json::Value, String> {
        let prompt = input.get("prompt").and_then(|p| p.as_str()).unwrap_or("").trim().to_string();
        if prompt.is_empty() {
            return Err("`prompt` is empty".into());
        }
        if self.ai.running() {
            let busy = self.ai.prompts.iter().rev().find(|p| p.route == self.ai.route && p.ended.is_none()).map(|p| format!(" ({})", p.id));
            return Err(format!("Plume's agent is still working on an earlier request{}; follow it with get_prompt_status", busy.unwrap_or_default()));
        }
        if let Some(ids) = input.get("ids").and_then(|v| v.as_array()) {
            let ids: Vec<String> = ids.iter().filter_map(|i| i.as_str().map(String::from)).collect();
            if let Some(bad) = ids.iter().find(|i| self.doc.node_by_id(i).is_none() && self.rnode_path(i).is_none()) {
                return Err(format!("no node with id {bad}"));
            }
            if !ids.is_empty() {
                self.selection = ids;
            }
        }
        let from = self.ai.items.len();
        let who = call.agent.clone().unwrap_or_else(|| "An agent outside Plume".into());
        self.ai.push(None, ChatItem::Note(format!("{who} asks:")));
        self.send_chat(ctx, prompt);
        if !self.ai.running() {
            let why = self.ai.items[from..].iter().rev().find_map(|e| match &e.item {
                ChatItem::Error(t) => Some(t.clone()),
                _ => None,
            });
            return Err(why.unwrap_or_else(|| "Plume's agent didn't start".into()));
        }
        if let Some(c) = &call.agent {
            self.notify(ctx, format!("{c} asked Plume's agent for a change"));
        }
        self.ai.prompt_seq += 1;
        let id = format!("prompt-{}", self.ai.prompt_seq);
        self.ai.prompts.push(ai::PromptRun { id: id.clone(), route: self.ai.route, from, main_ok: None, ended: None, status: serde_json::Value::Null });
        // Old ended runs go first once there are too many.
        while self.ai.prompts.len() > MAX_PROMPT_RUNS {
            match self.ai.prompts.iter().position(|p| p.ended.is_some()) {
                Some(i) => {
                    self.ai.prompts.remove(i);
                }
                None => break,
            }
        }
        let last = self.ai.prompts.len() - 1;
        self.ai.prompts[last].status = self.prompt_status(last);
        Ok(serde_json::json!({"prompt_id": id, "status": "in_progress",
            "note": "Plume's agent is working on it. Follow it with get_prompt_status (prompt_id, optionally wait_seconds) until it is finished or failed."}))
    }

    /// What get_prompt_status says about run `i` of this tab: its status, the main agent's
    /// words, errors, tool calls and the designers it started since the prompt.
    fn prompt_status(&self, i: usize) -> serde_json::Value {
        let run = &self.ai.prompts[i];
        let from = run.from.min(self.ai.items.len());
        let (mut reply, mut errors, mut designers, mut steps) = (Vec::new(), Vec::new(), Vec::new(), 0usize);
        // An outside agent's own steps (it may read the canvas while it waits) aren't the run's.
        for e in self.ai.items[from..].iter().filter(|e| e.key.as_deref() != Some(OUTSIDE_STEP)) {
            if let Some(w) = &e.who {
                if !designers.contains(w) {
                    designers.push(w.clone());
                }
            }
            match &e.item {
                ChatItem::Assistant(t) if e.who.is_none() && !t.trim().is_empty() => reply.push(t.trim().to_string()),
                ChatItem::Error(t) => errors.push(t.clone()),
                ChatItem::Tool { text, .. } if !text.starts_with("Skill · ") => steps += 1,
                _ => {}
            }
        }
        let status = match run.ended {
            None => "in_progress",
            Some(true) => "finished",
            Some(false) => "failed",
        };
        let mut r = serde_json::json!({"prompt_id": run.id, "status": status, "reply": reply.join("\n\n"), "steps": steps});
        if !errors.is_empty() {
            r["errors"] = serde_json::json!(errors);
        }
        if !designers.is_empty() {
            r["designers"] = serde_json::json!(designers);
        }
        r["note"] = serde_json::json!(match run.ended {
            None => "Plume's agent is still working; ask again (wait_seconds waits for it).",
            Some(true) => "Finished. Check the result with get_nodes or view_nodes.",
            Some(false) => "Failed: see errors. What it changed before failing stays on the canvas.",
        });
        r
    }

    /// Keep this tab's prompts current: refresh the ones in progress, end them once its agents
    /// have stopped, end those whose tab was closed, and answer the agents waiting on them.
    pub fn tick_prompts(&mut self, now: f64) -> bool {
        if self.ai.prompts.iter().all(|p| p.ended.is_some()) && self.ai.prompt_waits.is_empty() {
            return false;
        }
        let route = self.ai.route;
        let idle = !self.ai.running();
        let stopped = self.ai.cancel.load(std::sync::atomic::Ordering::SeqCst);
        for i in 0..self.ai.prompts.len() {
            let p = &self.ai.prompts[i];
            if p.ended.is_some() {
                continue;
            }
            if p.route != route {
                if !self.route_open(p.route) {
                    let p = &mut self.ai.prompts[i];
                    p.ended = Some(false);
                    p.status["status"] = "failed".into();
                    p.status["errors"] = serde_json::json!(["The Plume tab it ran in was closed."]);
                    p.status["note"] = "Failed: see errors.".into();
                }
                continue;
            }
            if idle {
                let ok = p.main_ok != Some(false) && !stopped;
                self.ai.prompts[i].ended = Some(ok);
            }
            let st = self.prompt_status(i);
            let p = &mut self.ai.prompts[i];
            p.status = st;
            if stopped && p.ended == Some(false) && p.status.get("errors").is_none() {
                p.status["errors"] = serde_json::json!(["Stopped in Plume."]);
            }
        }
        let prompts = &self.ai.prompts;
        let (ready, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.ai.prompt_waits)
            .into_iter()
            .partition(|w| now >= w.until || prompts.iter().find(|p| p.id == w.id).is_none_or(|p| p.ended.is_some()));
        self.ai.prompt_waits = keep;
        for w in &ready {
            let r = self.ai.prompts.iter().find(|p| p.id == w.id).map(|p| p.status.clone()).ok_or_else(|| format!("no prompt with id {}", w.id));
            let _ = w.reply.send(r);
        }
        !ready.is_empty()
    }

    /// `spawn_agents`: start designers for the given tasks, within what the person allowed.
    pub fn spawn_designers(&mut self, tasks: Vec<(Option<String>, String)>) -> Result<Vec<String>, String> {
        if self.ai.spawn_budget == 0 {
            return Err("No more designers can be started for this request (set parallel agents in the chat to allow more).".into());
        }
        let ctx = self.egui_ctx.clone().ok_or("Plume isn't ready")?;
        let state = self.state_note();
        let mut started = Vec::new();
        let first = self.ai.items.iter().filter(|e| matches!(e.item, ChatItem::Note(ref t) if t.starts_with("Started"))).count();
        for (i, (name, task)) in tasks.into_iter().take(self.ai.spawn_budget).enumerate() {
            let name = name.unwrap_or_else(|| format!("Designer {}", first + i + 2));
            let prompt = format!(
                "{task}\n\nYou are one of several designer agents working in parallel on the same canvas. Do only your own part; don't change frames the others are building.{state}"
            );
            self.ai.start(&ctx, Job { who: Some(name.clone()), prompt, images: vec![], spawn: false, subagent: true });
            started.push(name);
        }
        self.ai.spawn_budget -= started.len();
        self.ai.push(None, ChatItem::Note(format!("Started {}", started.join(", "))));
        Ok(started)
    }

    /// "Keep exploring": after a design is done, start the next variation until the count is reached.
    fn next_variation(&mut self, ctx: &egui::Context) {
        let Some(mut cook) = self.ai.cook.clone() else { return };
        if cook.done >= cook.total || self.ai.cancel.load(std::sync::atomic::Ordering::SeqCst) {
            self.ai.cook = None;
            return;
        }
        cook.done += 1;
        let (k, n) = (cook.done, cook.total);
        let prompt = match cook.mode {
            IterateMode::Layout => format!(
                "Variation {k} of {n}, layout. Copy the design you made for this request with copy_nodes (name_suffix \" · Layout {k}\"), then rework the copy's \
layout in a clearly different direction: structure, arrangement, hierarchy and proportions. Keep its visual style (colours, type, imagery) and its content. \
Don't change the earlier versions."
            ),
            IterateMode::Style => format!(
                "Variation {k} of {n}, style. Copy the design you made for this request with copy_nodes (name_suffix \" · Style {k}\"), then keep the copy's \
content and overall structure and take its visual style somewhere new: palette, typography, shape language, imagery and surface treatment. Don't change \
the earlier versions."
            ),
        };
        let label = match cook.mode {
            IterateMode::Layout => "layout",
            IterateMode::Style => "style",
        };
        self.ai.push(None, ChatItem::Note(format!("Variation {k} of {n} ({label})")));
        self.ai.cook = Some(cook);
        let state = self.state_note();
        self.ai.start(ctx, Job { who: None, prompt: format!("{prompt}{state}"), images: vec![], spawn: false, subagent: false });
    }

    /// Attach a file to the next message.
    pub fn attach(&mut self, path: &std::path::Path) {
        if self.client.is_some() {
            // A file of the desktop's disk: it is read there, when the message is sent.
            let name = path.to_string_lossy().rsplit(['/', '\\']).next().unwrap_or("file").to_string();
            if !self.ai.attachments.iter().any(|x| x.path == path) {
                self.ai.attachments.push(Attachment { path: path.to_path_buf(), name, text: None, image: None });
            }
            return;
        }
        match Attachment::load(path) {
            Ok(a) => {
                if !self.ai.attachments.iter().any(|x| x.path == a.path) {
                    self.ai.attachments.push(a);
                }
            }
            Err(e) => self.toast = Some((e, 0.0)),
        }
    }
}

/// Screenshot runs can open one of the chat's pop-ups (PLUME_SHOT_POPUP=model|parallel|cook|skills|settings)
/// so pictures of them can be taken.
fn shot_open(app: &App, name: &str) -> bool {
    app.screenshot_path.is_some() && std::env::var("PLUME_SHOT_POPUP").map(|v| v == name).unwrap_or(false)
}

fn open_for_shot(app: &App, r: &egui::Response, name: &str) {
    if shot_open(app, name) {
        egui::Popup::open_id(&r.ctx, egui::Popup::default_response_id(r));
    }
}

/// How long "Copied" shows on an error's copy button.
const COPIED_SECS: f64 = 1.5;
/// Longest error line shown in the chat, in characters.
const ERROR_SUMMARY_CHARS: usize = 140;

/// The short form of an error for the chat: its first line, cut at `ERROR_SUMMARY_CHARS`.
/// A program's own report after "Claude Code stopped (…)." (often the whole command line or
/// the person's message echoed back) is left for the copy.
pub fn error_summary(t: &str) -> String {
    let first = t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Something went wrong");
    let first = match first.find(" stopped (").and_then(|i| first[i..].find(").").map(|j| i + j + 2)) {
        Some(end) if end < first.len() => &first[..end],
        _ => first,
    };
    if first.chars().count() <= ERROR_SUMMARY_CHARS {
        return first.to_string();
    }
    let cut: String = first.chars().take(ERROR_SUMMARY_CHARS).collect();
    format!("{}…", cut.trim_end())
}

fn bubble(ui: &mut egui::Ui, fill: Color32, stroke: Color32, text: RichText) {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            // The caller may place the bubble with a right-aligned layout (the user's messages);
            // that should move the box only, so the text inside always reads from the left.
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add(egui::Label::new(text).wrap().selectable(true));
            });
        });
}

fn section_label(ui: &mut egui::Ui, t: &str) {
    ui.label(RichText::new(t.to_uppercase()).size(10.5).color(ui.visuals().weak_text_color()));
}

/// The key on the chat lines an outside MCP agent's steps write (`log_outside_step`).
const OUTSIDE_STEP: &str = "outside-step";

pub fn chat_panel(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let pal = app.palette();
    // Header: the project's conversations (a dropdown) and + for a new one. AI settings are in
    // the top bar's Settings and the model list.
    // A 40 px bar (32 px buttons, 4 px above and below) with a hairline at its foot; the
    // dropdown and + are centred on its middle line.
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), egui::Sense::hover());
    ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, pal.border));
    let inner = bar.shrink2(vec2(8.0, 4.0)).with_max_y(bar.bottom() - 4.5);
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        ui.set_min_height(inner.height());
        conversations_menu(app, ui, &ctx);
    });

    // Files dropped on the window while the chat is open are attached to the next message.
    // (A file dropped on a browser has no place on the desktop's disk, where attachments are
    // read: a browser client attaches with +.)
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
    for p in dropped {
        if app.client.is_none() {
            app.attach(&p);
        }
    }

    let mut send: Option<String> = None;
    let mut goto: Option<String> = None;
    let tone = pu::tone(&pal);
    egui::Panel::bottom("chat-composer").frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 12 }).fill(pal.panel)).show(ui, |ui| {
        composer(app, ui, &mut send);
    });

    // Conversation.
    egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(8.0);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if let Some(why) = app.ai.settings.not_ready() {
                bubble(ui, pal.accent_bg, pal.border, RichText::new(why).size(12.5));
                if ui.button("Open Settings").clicked() {
                    app.ai.draft = Some(app.ai.settings.clone());
                }
            }
            if app.ai.items.is_empty() {
                empty_state(app, ui, &mut send);
            }
            let mut last_who: Option<Option<String>> = None;
            for (i, e) in app.ai.items.iter().enumerate() {
                if e.who.is_some() && last_who.as_ref() != Some(&e.who) {
                    ui.label(RichText::new(format!("◆ {}", e.who.clone().unwrap_or_default())).size(11.0).strong().color(INDIGO));
                }
                last_who = Some(e.who.clone());
                match &e.item {
                    ChatItem::User(t) => {
                        ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                            ui.set_max_width(ui.available_width() * 0.88);
                            bubble(ui, pal.accent_bg, pal.accent_bg, RichText::new(t).size(13.0));
                        });
                    }
                    ChatItem::Assistant(t) => {
                        let t = t.trim();
                        if !t.is_empty() {
                            ui.add(egui::Label::new(RichText::new(t).size(13.0)).wrap().selectable(true));
                        }
                    }
                    ChatItem::Thinking(t) => {
                        let id = ui.make_persistent_id(("thinking", e.key.clone()));
                        egui::CollapsingHeader::new(RichText::new("💭 Thinking").size(11.5).color(pal.muted)).id_salt(id).default_open(false).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(t.trim()).size(11.5).italics().color(pal.muted)).wrap());
                        });
                    }
                    ChatItem::Tool { text, state } => {
                        let line = |mark: &str, c: Color32| RichText::new(format!("{mark} {text}")).size(11.5).color(c);
                        match state {
                            ToolState::Running => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(10.0));
                                    ui.label(RichText::new(text).size(11.5).color(pal.text));
                                });
                            }
                            ToolState::Ok => {
                                ui.label(line("✓", pal.muted));
                            }
                            ToolState::Failed => {
                                ui.label(line("✕", RED));
                            }
                        }
                    }
                    ChatItem::Note(t) => {
                        ui.label(RichText::new(format!("— {t} —")).size(11.5).italics().color(INDIGO));
                    }
                    ChatItem::Error(t) => {
                        // A short line in the chat; the whole text (commands, the message echoed
                        // back, logs) is one click away for reading elsewhere.
                        let copied_id = egui::Id::unique(("chat-error-copied", i));
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(0xd9, 0x4a, 0x38, 24))
                            .stroke(Stroke::new(1.0, RED))
                            .corner_radius(10)
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_max_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(error_summary(t)).size(12.5)).wrap());
                                ui.add_space(4.0);
                                let copied = ctx.data(|d| d.get_temp::<f64>(copied_id)).is_some_and(|at| App::now(&ctx) - at < COPIED_SECS);
                                let (icon, label) = if copied { (Icon::Check, "Copied") } else { (Icon::Copy, "Copy error") };
                                let r = pu::text_button(ui, &tone, Some(icon), label, None, false, false, 160.0).on_hover_text("Copy the whole error, to read it in a text editor");
                                if r.clicked() {
                                    ctx.copy_text(t.clone());
                                    ctx.data_mut(|d| d.insert_temp(copied_id, App::now(&ctx)));
                                }
                                if copied {
                                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                                }
                            });
                    }
                    ChatItem::Nodes(nodes) => {
                        // The layers sent with the message above, under its bubble on the right.
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min).with_main_wrap(true), |ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            ui.set_max_width(ui.available_width() * 0.88);
                            for (id, name) in nodes.iter().rev() {
                                let live = app.doc.node_by_id(id).map(doc::display_name);
                                let shown = live.clone().unwrap_or_else(|| name.clone());
                                let (r, _) = pu::badge(ui, &tone, Icon::Target, &shown, if live.is_some() { pal.selection } else { pal.muted }, false);
                                if live.is_some() {
                                    #[cfg(test)]
                                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("test-chip"), r.rect));
                                    let r = ui.interact(r.rect, r.id.with("goto"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Go to this layer");
                                    if r.clicked() {
                                        goto = Some(id.clone());
                                    }
                                } else {
                                    r.on_hover_text("This layer is no longer in the document");
                                }
                            }
                        });
                    }
                }
            }
            if app.ai.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let t = if app.ai.running > 1 { format!("{} designers working…", app.ai.running) } else { "Designing…".into() };
                    ui.label(RichText::new(t).size(12.0).color(pal.muted));
                });
            }
            ui.add_space(8.0);
        });
    });

    if let Some(text) = send {
        app.send_chat(&ctx, text);
    }
    if let Some(id) = goto {
        app.go_to_node(&id, App::now(&ctx));
    }
}

fn empty_state(app: &mut App, ui: &mut egui::Ui, send: &mut Option<String>) {
    let pal = app.palette();
    ui.add_space(ui.available_height().min(1200.0) * 0.12);
    ui.label(RichText::new("Ask me to design anything").strong().size(13.5));
    ui.add_space(2.0);
    for s in SUGGESTIONS {
        let b = egui::Button::new(RichText::new(s).size(12.0)).truncate().min_size(vec2(ui.available_width(), 28.0)).stroke(Stroke::new(1.0, pal.border)).fill(Color32::TRANSPARENT);
        if ui.add(b).on_hover_text(s).clicked() {
            *send = Some(s.to_string());
        }
    }
    ui.add_space(10.0);
    ui.label(RichText::new("Generate code").strong().size(13.0));
    ui.label(RichText::new("Select a frame and use Export → HTML in the top bar, or ask the agent to describe the build for your stack.").size(12.0).color(pal.muted));
    ui.add_space(6.0);
    ui.label(RichText::new("Attach context files").strong().size(13.0));
    ui.label(RichText::new("Drop a PNG/JPG, a DESIGN.md or any text file here, or attach with +. Type / for skills.").size(12.0).color(pal.muted));
}

fn composer(app: &mut App, ui: &mut egui::Ui, send: &mut Option<String>) {

    let pal = app.palette();
    let t = pu::tone(&pal);
    let ctx = ui.ctx().clone();
    let input_id = egui::Id::unique("chat-input");
    let focused = ui.memory(|m| m.has_focus(input_id));
    let card = egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, if focused { t.ring } else { t.border }))
        .corner_radius(12)
        .shadow(egui::Shadow { offset: [0, 1], blur: 3, spread: 0, color: Color32::from_black_alpha(if t.dark { 40 } else { 12 }) });
    let shown = card.show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        // Badges: what the agent will work on, the skills picked with /, attached files.
        let sel = app.selection_context();
        let has_badges = !sel.is_empty() || !app.ai.skills.is_empty() || !app.ai.attachments.is_empty();
        if has_badges {
            egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 10, top: 10, bottom: 0 }).show(ui, |ui| {
                // One row as wide as the input: every selected layer, skill and file side by side,
                // scrolled sideways (wheel or drag; no scroll bar, even on hover) with the edges fading
                // where more is hidden.
                ui.style_mut().always_scroll_the_only_direction = true;
                let out = egui::ScrollArea::horizontal().id_salt("chat-badges").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut deselect = None;
                        for id in app.selection.iter().take(500) {
                            let name = app.doc.node_by_id(id).map(doc::display_name).unwrap_or_else(|| id.clone());
                            let (r, removed) = pu::badge(ui, &t, Icon::Target, &name, pal.selection, true);
                            r.on_hover_text("Selected on the canvas: the agent works on it");
                            if removed {
                                deselect = Some(id.clone());
                            }
                        }
                        if let Some(id) = deselect {
                            app.selection.retain(|s| *s != id);
                        }
                        let mut remove_skill = None;
                        for (i, s) in app.ai.skills.iter().enumerate() {
                            if pu::badge(ui, &t, Icon::Slash, s, INDIGO, true).1 {
                                remove_skill = Some(i);
                            }
                        }
                        if let Some(i) = remove_skill {
                            app.ai.skills.remove(i);
                        }
                        let mut remove_file = None;
                        for (i, a) in app.ai.attachments.iter().enumerate() {
                            if pu::badge(ui, &t, Icon::File, &a.name, t.muted_fg, true).1 {
                                remove_file = Some(i);
                            }
                        }
                        if let Some(i) = remove_file {
                            app.ai.attachments.remove(i);
                        }
                    });
                });
                let r = out.inner_rect;
                let x = out.state.clamped_offset().x;
                let hidden_right = out.content_size.x - r.width() - x;
                pu::scroll_fade(ui.painter(), r, t.card, x > 0.5, hidden_right > 0.5);
            });
        }
        // The text area: no frame of its own, it grows to about eight lines and then scrolls.
        let running = app.ai.running();
        // While the skill list is open Tab picks from it: the text keeps the focus and never sees the
        // key, which would otherwise walk on to the next button.
        let picking = focused && app.ai.input.rsplit(char::is_whitespace).next().is_some_and(|w| w.starts_with('/'));
        let tab = picking && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
        let resp = egui::ScrollArea::vertical()
            .id_salt("chat-input-scroll")
            .max_height(200.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut app.ai.input)
                        .id(input_id)
                        .font(egui::FontId::proportional(14.0))
                        .text_color(t.fg)
                        .hint_text(RichText::new("Ask Plume to design something…  Type / to use a skill").color(t.muted_fg))
                        .desired_rows(2)
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 12, top: 12, bottom: 4 }))
                        .desired_width(f32::INFINITY)
                        .lock_focus(picking)
                        .return_key(Some(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter))),
                )
            })
            .inner;
        let enter = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        skill_picker(app, &resp, tab);

        // The toolbar: tools on the left, the model and the submit button on the right.
        egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 8, top: 0, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if pu::icon_button(ui, &t, Icon::Plus, false).on_hover_text("Attach a picture or a text file").clicked() {
                    crate::files::open_attach_dialog(app);
                }
                parallel_button(app, ui, &t);
                cook_button(app, ui, &t);
                if app.ai.pending_images > 0 {
                    ui.add_space(4.0);
                    ui.add(egui::Spinner::new().size(14.0).color(t.muted_fg)).on_hover_text(format!("{} image(s) on the way", app.ai.pending_images));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if running {
                        if pu::submit_button(ui, &t, Icon::Square, true).on_hover_text("Stop").clicked() {
                            app.ai.stop();
                        }
                    } else {
                        let can = !app.ai.input.trim().is_empty();
                        if (pu::submit_button(ui, &t, Icon::ArrowUp, can).on_hover_text("Send (Enter) · new line with Shift+Enter").clicked() || (enter && can)) && !running {
                            *send = Some(std::mem::take(&mut app.ai.input));
                        }
                    }
                    model_picker(app, ui, &ctx, &t);
                });
            });
        });
    });
    let card_rect = shown.response.rect;
    if focused {
        // shadcn's focus ring: 3 px of the ring colour at half strength around the border.
        ui.painter().rect_stroke(card_rect, 12.0, Stroke::new(3.0, t.ring.gamma_multiply(0.35)), egui::StrokeKind::Outside);
    }
}

/// Typing `/word` at the end of the message lists matching skills; picking one adds it as a chip.
fn skill_picker(app: &mut App, edit: &egui::Response, tab: bool) {
    let word = app.ai.input.rsplit(char::is_whitespace).next().unwrap_or("");
    if !(edit.has_focus() || shot_open(app, "skills")) || !word.starts_with('/') {
        return;
    }
    let q = word.trim_start_matches('/').to_lowercase();
    let matches: Vec<crate::skills::Skill> = app.ai.skill_list().into_iter().filter(|s| s.name.contains(&q) || s.description.to_lowercase().contains(&q)).collect();
    let mut picked = None;
    egui::Popup::from_response(edit).open(true).align(RectAlign::TOP_START).width(edit.rect.width()).show(|ui| {
        section_label(ui, "Skills");
        if matches.is_empty() {
            ui.label(RichText::new("No skill matches").weak());
        }
        for s in &matches {
            let r = ui.add(egui::Button::new(RichText::new(format!("/{}  ", s.name)).strong().size(12.0)).frame(false)).on_hover_text(&s.description);
            ui.label(RichText::new(&s.description).size(11.0).weak());
            if r.clicked() {
                picked = Some(s.name.clone());
            }
        }
    });
    if picked.is_none() && tab {
        picked = matches.first().map(|s| s.name.clone());
    }
    if let Some(name) = picked {
        let cut = app.ai.input.len() - word.len();
        app.ai.input.truncate(cut);
        if !app.ai.skills.contains(&name) {
            app.ai.skills.push(name);
        }
        edit.request_focus();
    }
}

/// ⚡ Nx: how many agents work on a request, and how.
fn parallel_button(app: &mut App, ui: &mut egui::Ui, t: &crate::prompt_ui::Tone) {
    let n = app.ai.settings.parallel;
    let accent = (n > 1).then_some(AMBER);
    let r = crate::prompt_ui::text_button(ui, t, Some(crate::prompt_ui::Icon::Zap), &if n > 1 { format!("{n}x") } else { String::new() }, accent, false, false, 80.0).on_hover_text("Number of agents");
    open_for_shot(app, &r, "parallel");
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&r).close_behavior(PopupCloseBehavior::CloseOnClickOutside).align(RectAlign::TOP_END).width(290.0).show(|ui| {
        section_label(ui, "Parallel agents");
        ui.horizontal(|ui| {
            for k in 1..=MAX_PARALLEL {
                let on = app.ai.settings.parallel == k;
                let b = egui::Button::new(RichText::new(format!("{k}x")).size(11.5).color(if on { AMBER } else { ui.visuals().text_color() })).selected(on).min_size(vec2(38.0, 24.0));
                if ui.add(b).clicked() {
                    app.ai.settings.parallel = k;
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
        let enabled = app.ai.settings.parallel > 1;
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                for (mode, title, desc) in [
                    (ParallelMode::Split, "Divide the work", "Each agent takes a different part of the request"),
                    (ParallelMode::SideBySide, "Compare versions", "Each agent does the whole request its own way"),
                ] {
                    let on = app.ai.settings.parallel_mode == mode;
                    let text = RichText::new(format!("{title}\n{desc}")).size(11.0);
                    if ui.add(egui::Button::new(text).wrap().selected(on).min_size(vec2(136.0, 48.0))).clicked() {
                        app.ai.settings.parallel_mode = mode;
                        changed = true;
                    }
                }
            });
        });
    });
    if changed {
        let _ = app.ai.settings.save();
    }
}

/// ⊞ Nx "Keep exploring": keep making variations after a design is done.
fn cook_button(app: &mut App, ui: &mut egui::Ui, t: &crate::prompt_ui::Tone) {
    let v = app.ai.settings.variants;
    let accent = (v > 1).then_some(INDIGO);
    let r = crate::prompt_ui::text_button(ui, t, Some(crate::prompt_ui::Icon::Grid), &if v > 1 { format!("{v}x") } else { String::new() }, accent, false, false, 80.0).on_hover_text("Keep exploring");
    open_for_shot(app, &r, "cook");
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&r).close_behavior(PopupCloseBehavior::CloseOnClickOutside).align(RectAlign::TOP_END).width(260.0).show(|ui| {
        ui.label(RichText::new("Keep exploring").strong().size(12.5));
        ui.label(RichText::new("Iterate on designs automatically").size(11.5).weak())
            .on_hover_text("When a design is finished, the agent goes on to make new variations until the count is reached.");
        ui.add_space(4.0);
        section_label(ui, "Iteration mode");
        ui.add_enabled_ui(app.ai.settings.variants > 1, |ui| {
            ui.horizontal(|ui| {
                for (mode, title, tip) in [
                    (IterateMode::Layout, "Layout", "Explore different layout directions while keeping the visual style in each variation."),
                    (IterateMode::Style, "Style", "Explore different visual styles, a new direction in each variation."),
                ] {
                    let on = app.ai.settings.iterate_mode == mode;
                    if ui.add(egui::Button::new(title).selected(on).min_size(vec2(116.0, 26.0))).on_hover_text(tip).clicked() {
                        app.ai.settings.iterate_mode = mode;
                        changed = true;
                    }
                }
            });
        });
        ui.add_space(4.0);
        section_label(ui, "Variants");
        egui::Grid::new("cook-variants").spacing(vec2(4.0, 4.0)).show(ui, |ui| {
            for k in 1..=MAX_VARIANTS {
                let on = app.ai.settings.variants == k;
                let label = if k == 1 { "Off".to_string() } else { k.to_string() };
                if ui.add(egui::Button::new(label).selected(on).min_size(vec2(116.0, 26.0))).clicked() {
                    app.ai.settings.variants = k;
                    changed = true;
                }
                if k % 2 == 0 {
                    ui.end_row();
                }
            }
        });
    });
    if changed {
        let _ = app.ai.settings.save();
    }
}

/// The model picker: models grouped by provider with a search box, effort for the chosen model,
/// the image model, and a way to add providers.
/// The model button and its popover (shadcn Command in a Popover): a search field, the models
/// grouped by provider with a check on the chosen one, the chosen model's effort as a toggle
/// group, and how pictures are made (placeholders only, or generated with an image model).
/// The chat header: the open conversation's name opens the list of this project's
/// conversations (each tab has its own); + starts a new one.
fn conversations_menu(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    let t = pu::tone(&app.palette());
    let busy = app.ai.running();
    let title = app.ai.current_title();
    let r = pu::text_button(ui, &t, None, &title, None, true, false, ui.available_width() - 40.0).on_hover_text("This project's conversations");
    open_for_shot(app, &r, "chats");
    open_for_shot(app, &r, "chats-list");
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let plus = ui.add_enabled_ui(!busy && !app.ai.items.is_empty(), |ui| pu::icon_button(ui, &t, Icon::Plus, false)).inner;
        let tip = if busy { "Wait for the AI or stop it to start a new conversation" } else if app.ai.items.is_empty() { "This conversation is new" } else { "New conversation" };
        if plus.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
            app.ai.new_chat();
        }
    });
    let mut open = None;
    let mut delete = None;
    let mut new = false;
    egui::Popup::menu(&r).frame(pu::menu_frame(&t)).close_behavior(PopupCloseBehavior::CloseOnClickOutside).align(RectAlign::BOTTOM_START).width(300.0).show(|ui| {
        ui.set_width(300.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        pu::menu_heading(ui, &t, &format!("Conversations in {}", app.active_label()));
        let count = |items: usize| if items == 1 { "1 message".to_string() } else { format!("{items} messages") };
        // The open conversation first, then the others, newest first.
        let mut rows: Vec<(u64, String, String, bool)> = vec![];
        let said = app.ai.items.iter().filter(|e| matches!(e.item, ChatItem::User(_)) && e.who.is_none()).count();
        rows.push((app.ai.chat_id, title.clone(), if said == 0 { "Open now · empty".into() } else { format!("Open now · {}", count(said)) }, true));
        for c in &app.ai.chats {
            rows.push((c.id, c.title.clone(), ai::ago(c.updated), false));
        }
        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.5).max(160.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (id, name, sub, current) in rows {
                let r = pu::menu_item(ui, &t, None, &name, Some(&sub), None, current, current || !busy);
                // × on hover deletes it (not the open, empty one).
                let deletable = !(current && app.ai.items.is_empty());
                if deletable && (r.hovered() || ui.rect_contains_pointer(r.rect)) && !(current && busy) {
                    let x = egui::Rect::from_center_size(egui::pos2(r.rect.right() - 18.0, r.rect.center().y), vec2(20.0, 20.0));
                    let xr = ui.interact(x, r.id.with("delete"), egui::Sense::click());
                    if xr.hovered() {
                        ui.painter().rect_filled(x, 5.0, t.pressed);
                    }
                    pu::icon(ui.painter(), Icon::X, x.shrink(4.0), if xr.hovered() { t.fg } else { t.muted_fg });
                    if xr.on_hover_text("Delete this conversation").clicked() {
                        delete = Some(id);
                        continue;
                    }
                }
                if r.clicked() && !current {
                    open = Some(id);
                }
                if !current && busy {
                    r.on_hover_text("Wait for the AI or stop it to switch conversations");
                }
            }
        });
        pu::menu_separator(ui, &t);
        if pu::menu_item(ui, &t, Some(Icon::Plus), "New conversation", None, None, false, !busy && !app.ai.items.is_empty()).clicked() {
            new = true;
        }
    });
    if let Some(id) = delete {
        app.ai.delete_chat(id);
    } else if let Some(id) = open {
        app.ai.open_chat(id);
    } else if new {
        app.ai.new_chat();
    }
}

fn model_picker(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, t: &crate::prompt_ui::Tone) {
    let current = ai::model_name(&app.ai.settings.model);
    let r = pu::text_button(ui, t, None, &current, None, true, false, ui.available_width() - 2.0).on_hover_text(format!(
        "Model, effort ({}) and pictures ({}) · via {}",
        ai::effort_label(app.ai.settings.effort()),
        if app.ai.settings.images_on() { ai::image_model(&app.ai.settings.image_model).name } else { "placeholders" },
        app.ai.settings.route()
    ));
    open_for_shot(app, &r, "model");
    let mut open_settings = false;
    let mut changed = false;
    let t = *t;
    egui::Popup::menu(&r).frame(pu::menu_frame(&t)).close_behavior(PopupCloseBehavior::CloseOnClickOutside).align(RectAlign::TOP_END).width(300.0).show(|ui| {
        ui.set_width(300.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        // Search.
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let (ir, _) = ui.allocate_exact_size(vec2(15.0, 30.0), egui::Sense::hover());
            pu::icon(ui.painter(), Icon::Search, egui::Rect::from_center_size(ir.center(), vec2(14.0, 14.0)), t.muted_fg);
            ui.add(egui::TextEdit::singleline(&mut app.ai.model_search).hint_text("Search models…").frame(egui::Frame::NONE).desired_width(f32::INFINITY).font(egui::FontId::proportional(13.0)));
        });
        pu::menu_separator(ui, &t);
        let q = app.ai.model_search.to_lowercase();
        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.42).max(160.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut any = false;
            let claude: Vec<(String, String, &str)> = app.ai.claude_models.list.iter().map(|m| (m.id.clone(), m.name.clone(), m.note())).collect();
            let gpt = GPT_MODELS.iter().map(|m| (m.id.to_string(), m.name.to_string(), m.note)).collect();
            for (provider, list) in [(Provider::Anthropic, claude), (Provider::OpenAi, gpt)] {
                let rows: Vec<_> = list.into_iter().filter(|(_, name, _)| q.is_empty() || name.to_lowercase().contains(&q)).collect();
                if rows.is_empty() {
                    continue;
                }
                any = true;
                pu::menu_heading(ui, &t, provider.name());
                let ready = app.ai.settings.provider_ready(provider);
                if !ready && pu::menu_item(ui, &t, Some(Icon::Plus), &format!("Connect {}", provider.name()), None, Some("Settings"), false, true).clicked() {
                    open_settings = true;
                }
                for (id, name, note) in rows {
                    let selected = crate::claude_models::same_model(&app.ai.settings.model, &id);
                    let r = pu::menu_item(ui, &t, None, &name, None, None, selected, ready);
                    let r = if note.is_empty() { r } else { r.on_hover_text(note) };
                    if r.clicked() && !selected {
                        app.ai.settings.model = id;
                        changed = true;
                    }
                }
            }
            if !any {
                ui.add_space(10.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("No model found.").size(12.5).color(t.muted_fg)));
                ui.add_space(10.0);
            }
        });
        // Effort of the chosen model.
        pu::menu_separator(ui, &t);
        pu::menu_heading(ui, &t, "Effort");
        let (efforts, cur) = match ai::provider_of(&app.ai.settings.model) {
            Provider::OpenAi => (&GPT_EFFORTS, &mut app.ai.settings.gpt_effort),
            _ => (&CLAUDE_EFFORTS, &mut app.ai.settings.claude_effort),
        };
        let opts: Vec<(&str, &str)> = efforts.iter().map(|e| (*e, ai::effort_label(e))).collect();
        let mut pick: &str = efforts.iter().find(|e| **e == cur.as_str()).copied().unwrap_or(efforts[0]);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 4.0);
                if pu::segmented(ui, &t, &mut pick, &opts, true) {
                    *cur = pick.to_string();
                    changed = true;
                }
            });
        });
        // Pictures: placeholders for pictures the person has, or generated when needed.
        pu::menu_separator(ui, &t);
        pu::menu_heading(ui, &t, "Pictures");
        let on = app.ai.settings.images_on();
        if pu::menu_item(ui, &t, Some(Icon::Square), "Placeholders only", Some("Tagged spots like <background_image> for your own"), None, !on, true).clicked() && !app.ai.settings.placeholders_only {
            app.ai.settings.placeholders_only = true;
            changed = true;
        }
        for m in IMAGE_MODELS {
            let ready = app.ai.settings.key_for(m.provider).is_some();
            let selected = on && app.ai.settings.image_model == m.id;
            let sub = if ready { "Generate pictures when needed".to_string() } else { format!("Needs a {} key", m.provider.name()) };
            let r = pu::menu_item(ui, &t, Some(Icon::Sparkle), m.name, Some(&sub), if ready { None } else { Some("Add key") }, selected, true);
            if r.clicked() {
                if ready {
                    app.ai.settings.image_model = m.id.to_string();
                    app.ai.settings.placeholders_only = false;
                    changed = true;
                } else {
                    open_settings = true;
                }
            }
        }
        pu::menu_separator(ui, &t);
        if pu::menu_item(ui, &t, Some(Icon::Plus), "Connect a provider", None, None, false, true).clicked() {
            open_settings = true;
        }
    });
    if changed {
        let _ = app.ai.settings.save();
    }
    if open_settings {
        egui::Popup::close_all(ctx);
        app.ai.draft = Some(app.ai.settings.clone());
    }
}

/// A small rounded status label ("Connected", "Installed", "Not found"...).
fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(11.0), fg);
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 20.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 10.0, bg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
}

const GREEN: Color32 = Color32::from_rgb(0x16, 0xa3, 0x4a);

/// "Connected" or "Not connected", in the colours of the theme.
fn status_pill(ui: &mut egui::Ui, t: &pu::Tone, ok: bool, yes: &str, no: &str) {
    if ok {
        pill(ui, yes, GREEN, GREEN.gamma_multiply(if t.dark { 0.22 } else { 0.12 }));
    } else {
        pill(ui, no, t.muted_fg, t.badge);
    }
}

/// A settings card: 10 px corners, a 1 px border, the card colour and 14 px of padding.
fn card<R>(ui: &mut egui::Ui, t: &pu::Tone, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A card's heading row: a title with a muted subtitle on the left, `right` on the right.
fn card_head(ui: &mut egui::Ui, t: &pu::Tone, title: &str, sub: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).strong().size(14.0).color(t.fg));
            if !sub.is_empty() {
                ui.label(RichText::new(sub).size(12.0).color(t.muted_fg));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

/// A 32 px button in shadcn's `default` (primary) or `outline` look.
fn button(ui: &mut egui::Ui, t: &pu::Tone, label: &str, primary: bool, enabled: bool) -> egui::Response {
    let (fill, fg, stroke) = if primary { (t.primary, t.primary_fg, Stroke::NONE) } else { (t.card, t.fg, Stroke::new(1.0, t.border)) };
    let b = egui::Button::new(RichText::new(label).size(13.0).color(fg)).fill(fill).stroke(stroke).corner_radius(8).min_size(vec2(0.0, 32.0));
    let r = ui.add_enabled(enabled, b);
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r
}

/// One API key field: hidden by default with a Show toggle, and a note when an environment
/// variable already provides the key.
fn key_field(ui: &mut egui::Ui, t: &pu::Tone, key: &mut String, hint: &str, env: &[&str]) {
    let shown_id = egui::Id::unique(("key-shown", hint));
    let mut shown = ui.data(|d| d.get_temp::<bool>(shown_id)).unwrap_or(false);
    ui.label(RichText::new("API key").size(12.0).color(t.muted_fg));
    ui.horizontal(|ui| {
        let w = ui.available_width() - 64.0;
        egui::Frame::new().fill(t.card).stroke(Stroke::new(1.0, t.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(key).password(!shown).hint_text(hint).frame(egui::Frame::NONE).desired_width(w - 22.0).font(egui::FontId::monospace(12.5)));
        });
        if button(ui, t, if shown { "Hide" } else { "Show" }, false, true).clicked() {
            shown = !shown;
        }
    });
    ui.data_mut(|d| d.insert_temp(shown_id, shown));
    if key.trim().is_empty() {
        if let Some(v) = env.iter().find(|v| std::env::var(v).map(|k| !k.trim().is_empty()).unwrap_or(false)) {
            ui.label(RichText::new(format!("Using {v} from the environment.")).size(11.5).color(t.muted_fg));
        }
    }
}

/// An optional base URL for a provider's API (a proxy, a gateway, a compatible server): empty
/// keeps the provider's own address, shown as the hint.
fn url_field(ui: &mut egui::Ui, t: &pu::Tone, url: &mut String, default: &str) {
    ui.label(RichText::new("Custom URL (optional)").size(12.0).color(t.muted_fg));
    egui::Frame::new().fill(t.card).stroke(Stroke::new(1.0, t.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
        ui.add(egui::TextEdit::singleline(url).hint_text(format!("Default: {default}")).frame(egui::Frame::NONE).desired_width(ui.available_width()).font(egui::FontId::monospace(12.5)));
    });
    let u = url.trim();
    if !u.is_empty() && !u.starts_with("https://") && !u.starts_with("http://") {
        ui.label(RichText::new("Start the URL with https:// or http://.").size(11.5).color(AMBER));
    }
}

/// The providers part of Settings and of the first-run setup: one card per provider.
/// (`client`: in a browser, where the keys are the desktop's and never shown.)
fn providers_form(ui: &mut egui::Ui, t: &pu::Tone, d: &mut ai::AiSettings, client: bool) {
    let claude_found = d.claude();
    ui.spacing_mut().item_spacing.y = 8.0;
    card(ui, t, |ui| {
        let ok = match d.claude_via {
            ClaudeVia::ClaudeCode => claude_found.is_some(),
            ClaudeVia::ApiKey => d.anthropic_key().is_some(),
        };
        card_head(ui, t, "Anthropic", "Claude models for the chat", |ui| status_pill(ui, t, ok, "Connected", "Not connected"));
        ui.add_space(4.0);
        pu::segmented(ui, t, &mut d.claude_via, &[(ClaudeVia::ClaudeCode, if client { "Claude Code on the desktop" } else { "Claude Code on this computer" }), (ClaudeVia::ApiKey, "Anthropic API key")], true);
        match d.claude_via {
            ClaudeVia::ClaudeCode => {
                let s = match &claude_found {
                    Some(p) => format!("Uses your Claude sign-in. Found at {}; Plume's tools are attached through MCP.", p.display()),
                    None => "Claude Code wasn't found. Install it and sign in, or use an API key.".into(),
                };
                ui.label(RichText::new(s).size(12.0).color(if claude_found.is_some() { t.muted_fg } else { AMBER }));
            }
            ClaudeVia::ApiKey => {
                key_field(ui, t, &mut d.anthropic_key, "sk-ant-…", &["ANTHROPIC_API_KEY"]);
                url_field(ui, t, &mut d.anthropic_url, ai::DEFAULT_ANTHROPIC_URL);
            }
        }
    });
    card(ui, t, |ui| {
        card_head(ui, t, "OpenAI", "GPT models for the chat and OpenAI Image for pictures", |ui| status_pill(ui, t, d.openai_key().is_some(), "Connected", "Not connected"));
        ui.add_space(4.0);
        key_field(ui, t, &mut d.openai_key, "sk-…", &["OPENAI_API_KEY"]);
        url_field(ui, t, &mut d.openai_url, ai::DEFAULT_OPENAI_URL);
    });
    card(ui, t, |ui| {
        card_head(ui, t, "Google", "Nano Banana for pictures", |ui| status_pill(ui, t, d.google_key().is_some(), "Connected", "Not connected"));
        ui.add_space(4.0);
        key_field(ui, t, &mut d.google_key, "AIza…", &["GEMINI_API_KEY", "GOOGLE_API_KEY"]);
        url_field(ui, t, &mut d.google_url, ai::DEFAULT_GOOGLE_URL);
    });
    let kept = if client {
        "🔒 Keys are kept by Plume on the desktop and never sent back here: a field left empty keeps the key it has. A key typed here travels to it once."
    } else {
        "🔒 Keys stay on this computer, in a file only you can read."
    };
    ui.label(RichText::new(kept).size(11.5).color(t.muted_fg));
}

/// Copy the provider fields of a draft into the settings and save them.
fn save_providers(app: &mut App, ctx: &egui::Context, d: &ai::AiSettings) {
    let s = &mut app.ai.settings;
    s.claude_via = d.claude_via;
    s.anthropic_key = d.anthropic_key.clone();
    s.openai_key = d.openai_key.clone();
    s.google_key = d.google_key.clone();
    s.anthropic_url = d.anthropic_url.trim().to_string();
    s.openai_url = d.openai_url.trim().to_string();
    s.google_url = d.google_url.trim().to_string();
    if let Err(e) = s.save() {
        app.notify(ctx, format!("Couldn't save the settings: {e}"));
    }
    // A Claude conversation can't move between Claude Code and the API.
    app.ai.history.clear();
    app.ai.session = None;
}

const THEMES: [(ai::ThemeMode, &str, &str); 3] =
    [(ai::ThemeMode::Light, "Light", "Light panels and canvas"), (ai::ThemeMode::Dark, "Dark", "Dark panels and canvas"), (ai::ThemeMode::System, "System", "Follows your computer")];

/// A miniature of Plume in one theme: a title bar, the layers panel, the canvas with a frame,
/// and the chat panel.
fn theme_miniature(p: &egui::Painter, r: egui::Rect, dark: bool) {
    let pal = crate::theme::palette(dark);
    p.rect_filled(r, 6.0, pal.canvas);
    let bar = egui::Rect::from_min_size(r.min, vec2(r.width(), 10.0));
    p.rect_filled(bar, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, pal.panel);
    let side = r.width() * 0.22;
    let left = egui::Rect::from_min_max(egui::pos2(r.left(), bar.bottom()), egui::pos2(r.left() + side, r.bottom()));
    let right = egui::Rect::from_min_max(egui::pos2(r.right() - side, bar.bottom()), r.max);
    p.rect_filled(left, egui::CornerRadius { nw: 0, ne: 0, sw: 6, se: 0 }, pal.panel);
    p.rect_filled(right, egui::CornerRadius { nw: 0, ne: 0, sw: 0, se: 6 }, pal.panel);
    for i in 0..3 {
        let y = left.top() + 8.0 + i as f32 * 8.0;
        p.rect_filled(egui::Rect::from_min_size(egui::pos2(left.left() + 5.0, y), vec2(side - 12.0 - i as f32 * 4.0, 3.0)), 1.5, pal.muted.gamma_multiply(0.6));
    }
    let frame = egui::Rect::from_min_max(egui::pos2(left.right() + 10.0, bar.bottom() + 10.0), egui::pos2(right.left() - 10.0, r.bottom() - 10.0));
    p.rect_filled(frame, 3.0, if dark { Color32::from_rgb(0x2a, 0x2a, 0x30) } else { Color32::WHITE });
    p.rect_filled(egui::Rect::from_min_size(frame.min + vec2(6.0, 6.0), vec2(frame.width() * 0.5, 4.0)), 2.0, INDIGO);
    p.rect_filled(egui::Rect::from_min_size(egui::pos2(right.left() + 5.0, right.bottom() - 14.0), vec2(side - 10.0, 9.0)), 3.0, pal.canvas);
    p.rect_stroke(r, 6.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
}

/// The theme choice as three cards with a miniature of the app in each (System shows both).
fn theme_cards(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, t: &pu::Tone) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let w = ((ui.available_width() - 20.0) / 3.0).floor();
        for (mode, label, hint) in THEMES {
            let on = app.ai.settings.theme == mode;
            let (rect, r) = ui.allocate_exact_size(vec2(w, w * 0.62 + 52.0), egui::Sense::click());
            let p = ui.painter();
            p.rect_filled(rect, 10.0, t.card);
            let mini = egui::Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(w - 20.0, w * 0.62 - 10.0));
            match mode {
                ai::ThemeMode::Light => theme_miniature(p, mini, false),
                ai::ThemeMode::Dark => theme_miniature(p, mini, true),
                ai::ThemeMode::System => {
                    let (a, b) = mini.split_left_right_at_fraction(0.5);
                    theme_miniature(&p.with_clip_rect(a), mini, false);
                    theme_miniature(&p.with_clip_rect(b), mini, true);
                }
            }
            p.text(egui::pos2(rect.left() + 12.0, mini.bottom() + 10.0), egui::Align2::LEFT_TOP, label, egui::FontId::proportional(13.5), t.fg);
            p.text(egui::pos2(rect.left() + 12.0, mini.bottom() + 28.0), egui::Align2::LEFT_TOP, hint, egui::FontId::proportional(11.5), t.muted_fg);
            if on {
                p.circle_filled(egui::pos2(rect.right() - 18.0, mini.bottom() + 18.0), 8.0, INDIGO);
                p.text(egui::pos2(rect.right() - 18.0, mini.bottom() + 18.0), egui::Align2::CENTER_CENTER, "✓", egui::FontId::proportional(10.0), Color32::WHITE);
            }
            let stroke = if on { Stroke::new(2.0, INDIGO) } else if r.hovered() { Stroke::new(1.0, t.ring) } else { Stroke::new(1.0, t.border) };
            p.rect_stroke(rect, 10.0, stroke, egui::StrokeKind::Inside);
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() {
                app.set_theme_mode(ctx, mode);
            }
        }
    });
}

/// Installing Plume's MCP server into the agent apps found on this computer: one row per app.
fn mcp_installer(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, t: &pu::Tone, results: &mut Vec<(String, Result<String, String>)>) {
    let apps = crate::mcp::agent_apps();
    let mut install: Vec<&str> = vec![];
    card(ui, t, |ui| {
        for (i, a) in apps.iter().enumerate() {
            if i > 0 {
                ui.add_space(2.0);
                let y = ui.cursor().top();
                ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, t.border));
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                ui.label(RichText::new(a.name).size(13.5).color(t.fg));
                if a.installed {
                    pill(ui, "Installed", GREEN, GREEN.gamma_multiply(if t.dark { 0.22 } else { 0.12 }));
                } else if a.found {
                    pill(ui, "Found", t.fg, t.badge);
                } else {
                    pill(ui, "Not found", t.muted_fg, t.badge);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if a.installed { "Reinstall" } else { "Install" };
                    if button(ui, t, label, false, a.found || a.id != "claude_code").clicked() {
                        install.push(a.id);
                    }
                });
            });
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let missing: Vec<&str> = apps.iter().filter(|a| a.found && !a.installed).map(|a| a.id).collect();
        if button(ui, t, "Install in all found apps", true, !missing.is_empty()).clicked() {
            install.extend(missing);
        }
        if button(ui, t, "Copy config for other apps", false, true).clicked() {
            ctx.copy_text(crate::mcp::client_config_json());
            results.push(("Other apps".into(), Ok("Copied. Paste it into the app's MCP settings.".into())));
        }
    });
    for id in install {
        let name = apps.iter().find(|a| a.id == id).map(|a| a.name).unwrap_or(id);
        results.retain(|(n, _)| n != name);
        results.push((name.to_string(), crate::mcp::install_into(id)));
        app.ensure_bridge(ctx);
    }
    for (name, r) in results.iter() {
        let (s, c) = match r {
            Ok(m) => (format!("✓ {name}: {m}"), t.fg),
            Err(e) => (format!("✕ {name}: {e}"), RED),
        };
        ui.label(RichText::new(s).size(12.0).color(c));
    }
    ui.label(RichText::new("Plume must be open for those apps to reach the canvas. Each changed settings file is first saved beside itself as .plume-backup.").size(11.5).color(t.muted_fg));
}

/// A shadcn Switch: a 36 × 20 px track whose knob sits right when on. True when it was flipped.
#[cfg(not(target_arch = "wasm32"))]
fn switch(ui: &mut egui::Ui, t: &pu::Tone, on: &mut bool, name: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(36.0, 20.0), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, name));
    if r.clicked() {
        *on = !*on;
    }
    let p = ui.painter();
    p.rect_filled(rect, 10.0, if *on { t.primary } else { t.pressed });
    let x = if *on { rect.right() - 10.0 } else { rect.left() + 10.0 };
    p.circle_filled(egui::pos2(x, rect.center().y), 8.0, if *on { t.primary_fg } else { t.card });
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r.clicked()
}

/// A shadcn Checkbox with its label and a muted line under it. True when it was flipped.
#[cfg(not(target_arch = "wasm32"))]
fn check_row(ui: &mut egui::Ui, t: &pu::Tone, on: &mut bool, label: &str, sub: &str) -> bool {
    let r = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 18.0), egui::Sense::hover());
            let b = egui::Rect::from_center_size(rect.center(), vec2(16.0, 16.0));
            let p = ui.painter();
            if *on {
                p.rect_filled(b, 4.0, t.primary);
                p.text(b.center(), egui::Align2::CENTER_CENTER, "✓", egui::FontId::proportional(11.0), t.primary_fg);
            } else {
                p.rect_filled(b, 4.0, t.card);
                p.rect_stroke(b, 4.0, Stroke::new(1.0, t.ring), egui::StrokeKind::Inside);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(label).size(13.5).color(t.fg));
                ui.label(RichText::new(sub).size(12.0).color(t.muted_fg));
            });
        })
        .response
        .interact(egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, label));
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if r.clicked() {
        *on = !*on;
    }
    r.clicked()
}

/// One of the mirror's links in a read-only field, with Copy and (for this computer's) Open.
#[cfg(not(target_arch = "wasm32"))]
fn link_row(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, t: &pu::Tone, label: &str, link: &str, open: bool) {
    if !label.is_empty() {
        ui.label(RichText::new(label).size(12.0).color(t.muted_fg));
    }
    ui.horizontal(|ui| {
        let w = ui.available_width() - if open { 132.0 } else { 68.0 };
        egui::Frame::new().fill(t.card).stroke(Stroke::new(1.0, t.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            let mut shown = link.to_string();
            ui.add(egui::TextEdit::singleline(&mut shown).frame(egui::Frame::NONE).desired_width(w - 22.0).font(egui::FontId::monospace(12.5)));
        });
        if button(ui, t, "Copy", false, true).clicked() {
            ctx.copy_text(link.to_string());
            app.notify(ctx, "Link copied");
        }
        if open && button(ui, t, "Open", false, true).clicked() {
            ctx.open_url(egui::OpenUrl::new_tab(link));
        }
    });
}

/// The Web tab of Settings: the mirror's switch, who may reach it, and its links.
#[cfg(not(target_arch = "wasm32"))]
fn web_mirror_form(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, t: &pu::Tone) {
    ui.spacing_mut().item_spacing.y = 8.0;
    let mut changed = false;
    let mut new_key = false;
    card(ui, t, |ui| {
        let mut on = app.ai.settings.mirror;
        card_head(ui, t, "Mirror on the web", "Lets a browser reach this Plume while it is open", |ui| {
            changed |= switch(ui, t, &mut on, "Mirror on the web");
        });
        app.ai.settings.mirror = on;
        ui.add_space(6.0);
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, t.border));
        ui.add_space(6.0);
        let mut local = app.ai.settings.mirror_local_only;
        changed |= check_row(ui, t, &mut local, "Only on this computer (localhost)", "Other devices can't reach it. Clear this to open it to your network.");
        app.ai.settings.mirror_local_only = local;
    });
    if changed {
        if let Err(e) = app.ai.settings.save() {
            app.notify(ctx, format!("Couldn't save the settings: {e}"));
        }
        app.apply_mirror(ctx);
    }
    if let Some(e) = app.mirror.error.clone() {
        ui.label(RichText::new(format!("✕ {e}")).size(12.0).color(RED));
    }
    let links = app.mirror.links();
    if !links.is_empty() {
        card(ui, t, |ui| {
            let port = app.mirror.server.as_ref().map(|s| s.addr.port()).unwrap_or(0);
            card_head(ui, t, "Links", &format!("Listening on port {port}"), |ui| status_pill(ui, t, app.mirror.watched(), "A browser is connected", "No browser connected"));
            ui.add_space(4.0);
            // Two ways in, each with its own link: the design drawn by the browser itself, and
            // this window sent as pictures.
            let live = app.mirror.client_links();
            let ways = [("Live canvas", "Plume running in the browser itself, so nothing waits: the design, the tabs, the chat and the files of this computer. The agents work here.", live), ("Whole window", "This window sent as pictures: everything in it, with a short delay.", links.clone())];
            let both = !ways[0].2.is_empty();
            for (name, about, links) in ways {
                let Some(first) = links.first() else { continue };
                // The heading stands in for the first link's label when there are two ways in.
                if both {
                    ui.label(RichText::new(name).size(13.0).strong().color(t.fg));
                    ui.label(RichText::new(about).size(12.0).color(t.muted_fg));
                }
                link_row(app, ui, ctx, t, if both && links.len() == 1 { "" } else { "On this computer" }, first, true);
                if let Some(l) = links.get(1) {
                    link_row(app, ui, ctx, t, "From other devices on your network", l, false);
                }
                ui.add_space(4.0);
            }
            if links.len() < 2 && !app.ai.settings.mirror_local_only {
                ui.label(RichText::new("This computer has no network address right now.").size(12.0).color(t.muted_fg));
            }
            if port != app.ai.settings.mirror_port {
                ui.label(RichText::new(format!("Port {} was taken (another Plume window?), so this window uses {port}.", app.ai.settings.mirror_port)).size(12.0).color(AMBER));
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if button(ui, t, "New link", false, true).clicked() {
                    new_key = true;
                }
                ui.label(RichText::new("Makes a new key. The old links stop working.").size(12.0).color(t.muted_fg));
            });
        });
        if !app.ai.settings.mirror_local_only {
            ui.label(RichText::new("⚠ Anyone on your network who has the link can use this Plume, and through it open and save files on this computer. The link isn't encrypted on the way: use it on networks you trust.").size(12.0).color(AMBER));
        }
        // The pill follows browsers coming and going.
        ctx.request_repaint_after(std::time::Duration::from_millis(1000));
    }
    if new_key {
        app.ai.settings.mirror_key = crate::mirror::new_token();
        if let Err(e) = app.ai.settings.save() {
            app.notify(ctx, format!("Couldn't save the settings: {e}"));
        }
        app.apply_mirror(ctx);
    }
    ui.label(RichText::new("🔒 The link carries a key: without it the port answers nothing. Keep it like a password.").size(11.5).color(t.muted_fg));
}

/// The first-run setup (also Help → Welcome setup…): theme, AI providers, MCP in other agent apps.
pub fn onboarding_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut o) = app.ai.onboarding.take() else { return };
    const STEPS: [&str; 3] = ["Theme", "AI providers", "MCP"];
    let mut finish = false;
    let pal = app.palette();
    let t = pu::tone(&pal);
    let modal = egui::Modal::new(egui::Id::unique("onboarding")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.horizontal(|ui| {
            for (i, name) in STEPS.iter().enumerate() {
                let current = i as u8 == o.step;
                let c = if current { INDIGO } else if (i as u8) < o.step { pal.text } else { pal.muted };
                let t = RichText::new(format!("{} {name}", if (i as u8) < o.step { "✓".to_string() } else { (i + 1).to_string() })).size(12.0).color(c);
                if ui.add(egui::Label::new(if current { t.strong() } else { t }).sense(egui::Sense::click())).clicked() {
                    o.step = i as u8;
                }
                if i + 1 < STEPS.len() {
                    ui.label(RichText::new("—").color(pal.muted));
                }
            }
        });
        ui.add_space(10.0);
        match o.step {
            0 => {
                ui.label(RichText::new("Welcome to Plume").strong().size(20.0));
                ui.label(RichText::new("Three quick choices and you're ready to design. Everything can be changed later in Settings.").color(pal.muted));
                ui.add_space(12.0);
                ui.label(RichText::new("Choose a theme").strong().size(14.0));
                ui.add_space(4.0);
                theme_cards(app, ui, ctx, &t);
            }
            1 => {
                ui.label(RichText::new("Connect your AI").strong().size(16.0));
                ui.label(RichText::new("The chat designs on the canvas with Claude or GPT, and makes pictures with Nano Banana or OpenAI Image. Connect at least one; the model is picked in the chat.").color(pal.muted));
                ui.add_space(8.0);
                providers_form(ui, &t, &mut o.draft, false);
                ui.add_space(4.0);
                let ready = match (o.draft.claude_via, o.draft.claude().is_some()) {
                    (ClaudeVia::ClaudeCode, true) => true,
                    _ => o.draft.anthropic_key().is_some() || o.draft.openai_key().is_some(),
                };
                if !ready {
                    ui.label(RichText::new("Nothing is connected yet. You can skip this and connect later in Settings.").size(11.5).color(AMBER));
                }
            }
            _ => {
                ui.label(RichText::new("Use Plume from your AI apps").strong().size(16.0));
                ui.label(RichText::new("Install Plume's MCP server and Claude Code, Codex, Cursor and other agents can read and edit the open design.").color(pal.muted));
                ui.add_space(8.0);
                let mut results = std::mem::take(&mut o.results);
                mcp_installer(app, ui, ctx, &t, &mut results);
                o.results = results;
            }
        }
        ui.add_space(14.0);
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Skip setup").clicked() {
                finish = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let last = o.step as usize + 1 >= STEPS.len();
                let next = egui::Button::new(RichText::new(if last { "Start designing" } else { "Continue" }).color(Color32::WHITE)).fill(INDIGO);
                if ui.add(next).clicked() {
                    if o.step == 1 {
                        let d = o.draft.clone();
                        save_providers(app, ctx, &d);
                    }
                    if last {
                        finish = true;
                    } else {
                        o.step += 1;
                    }
                }
                if o.step > 0 && ui.button("Back").clicked() {
                    o.step -= 1;
                }
            });
        });
    });
    if modal.should_close() {
        finish = true;
    }
    if finish {
        app.ai.settings.onboarded = true;
        if let Err(e) = app.ai.settings.save() {
            app.notify(ctx, format!("Couldn't save the settings: {e}"));
        }
    } else {
        app.ai.onboarding = Some(o);
    }
}

/// The tabs of Settings, in order.
const SETTINGS_TABS: [&str; 4] = ["Providers", "Appearance", "MCP", "Web"];

/// Which Settings tab is open (kept in egui's memory; `PLUME_SHOT_POPUP=settings<n>` picks one).
pub fn settings_tab_id() -> egui::Id {
    egui::Id::unique("settings-tab")
}

/// Settings: a window with a tab per part (providers and their keys, the theme, connecting other
/// agents through MCP, the web mirror). The model, effort and image model are chosen in the chat.
/// Provider changes wait for Save; the theme, MCP installs and the web mirror apply at once.
pub fn settings_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut d) = app.ai.draft.take() else { return };
    let pal = app.palette();
    let t = pu::tone(&pal);
    // A browser client sets what is the desktop's to choose from anywhere: providers and
    // the theme. Connecting other apps and the web link itself are set where they are.
    let client = app.client.is_some();
    let tabs: &[&str] = if client { &SETTINGS_TABS[..2] } else { &SETTINGS_TABS };
    let mut tab = ctx.data(|m| m.get_temp::<u8>(settings_tab_id())).unwrap_or(0).min(tabs.len() as u8 - 1);
    let mut save = false;
    let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let frame = egui::Frame::new()
        .fill(if t.dark { pal.panel } else { Color32::from_rgb(0xfa, 0xfa, 0xfa) })
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(14)
        .inner_margin(egui::Margin::same(20))
        .shadow(egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if t.dark { 120 } else { 40 }) });
    // A dialog over a dimmed app (shadcn Dialog); a click outside doesn't throw away typed keys.
    egui::Modal::new(egui::Id::unique("settings"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(if t.dark { 140 } else { 70 }))
        .show(ctx, |ui| {
            ui.set_width(620.0);
            // Heading and close button.
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("Settings").strong().size(18.0).color(t.fg));
                    ui.label(RichText::new("Connect providers, pick a theme and use Plume from other AI apps.").size(12.5).color(t.muted_fg));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if pu::icon_button(ui, &t, Icon::X, false).on_hover_text("Close without saving (Esc)").clicked() {
                        cancel = true;
                    }
                });
            });
            ui.add_space(14.0);
            // The tab bar (shadcn Tabs): a muted track, the open tab raised.
            let mut picked = tab;
            let options: Vec<(u8, &str)> = tabs.iter().enumerate().map(|(i, name)| (i as u8, *name)).collect();
            pu::segmented(ui, &t, &mut picked, &options, false);
            tab = picked;
            ui.add_space(14.0);
            let body_h = (ctx.content_rect().height() - 260.0).clamp(240.0, 470.0);
            egui::ScrollArea::vertical().id_salt(("settings-body", tab)).max_height(body_h).min_scrolled_height(body_h).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width() - 6.0);
                match tab {
                    0 => {
                        section_intro(ui, &t, "AI providers", "Plume designs with Claude or GPT and makes pictures with Nano Banana or OpenAI Image. Connect at least one; the model is picked in the chat.");
                        providers_form(ui, &t, &mut d, client);
                    }
                    1 => {
                        section_intro(ui, &t, "Theme", if client { "Applies to Plume on the desktop and here." } else { "Applies to the panels and the canvas right away." });
                        theme_cards(app, ui, ctx, &t);
                    }
                    2 => {
                        section_intro(ui, &t, "Use Plume from other AI apps", "Install Plume's MCP server and Claude Code, Codex, Cursor and other agents can read and edit the open design.");
                        let mut results = std::mem::take(&mut app.ai.mcp_results);
                        mcp_installer(app, ui, ctx, &t, &mut results);
                        app.ai.mcp_results = results;
                    }
                    _ => {
                        section_intro(ui, &t, "Use Plume from a browser", "Leave Plume open here and reach it from a browser: work on the design there, or in this same window from there.");
                        #[cfg(not(target_arch = "wasm32"))]
                        web_mirror_form(app, ui, ctx, &t);
                    }
                }
            });
            ui.add_space(12.0);
            let y = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, t.border));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Provider changes are kept when you save. Everything else applies at once.").size(11.5).color(t.muted_fg));
                let _ = client;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, &t, "  Save  ", true, true).clicked() {
                        save = true;
                    }
                    if button(ui, &t, "Cancel", false, true).clicked() {
                        cancel = true;
                    }
                });
            });
        });
    ctx.data_mut(|m| m.insert_temp(settings_tab_id(), tab));
    if save {
        // Only the provider part comes from the window; chat choices stay as picked meanwhile.
        save_providers(app, ctx, &d);
    } else if !cancel {
        app.ai.draft = Some(d);
    }
}

/// A tab's heading with a muted line under it.
fn section_intro(ui: &mut egui::Ui, t: &pu::Tone, title: &str, text: &str) {
    ui.label(RichText::new(title).strong().size(15.0).color(t.fg));
    ui.label(RichText::new(text).size(12.5).color(t.muted_fg));
    ui.add_space(8.0);
}

impl App {
    /// Which agent a tool call comes from: "main" for the chat's own agent (directly or through
    /// its Claude Code run), a designer's name, or the name an outside MCP agent gave.
    fn agent_key(&self, call: &ai::ToolCall) -> String {
        if call.preview.is_some() {
            return call.agent.clone().unwrap_or_else(|| "main".into());
        }
        match call.agent.as_deref() {
            Some("Claude Code") if self.ai.active.contains("main") => "main".into(),
            Some(a) => a.to_string(),
            None => "MCP agent".into(),
        }
    }

    /// Write an outside MCP agent's step into the open tab's chat, under the agent's name: its
    /// `note` (what it is doing, in its own words) as its text, then the step as a tool line. An
    /// outside agent's chat lives in its own terminal or app, so without this the person watching
    /// Plume sees the canvas change and nothing in the chat. Plume's own agents (a tab's Claude
    /// Code run tags its calls with `route`, API agents with `preview`) already stream there.
    fn log_outside_step(&mut self, call: &ai::ToolCall, note: Option<String>, input: &serde_json::Value, ok: bool) {
        if call.route.is_some() || call.preview.is_some() {
            return;
        }
        let who = Some(call.agent.clone().unwrap_or_else(|| "MCP agent".into()));
        let key = Some(OUTSIDE_STEP.to_string());
        if let Some(n) = note {
            self.ai.items.push(ai::Entry { who: who.clone(), key: key.clone(), item: ChatItem::Assistant(n) });
        }
        let state = if ok { ToolState::Ok } else { ToolState::Failed };
        self.ai.items.push(ai::Entry { who, key, item: ChatItem::Tool { text: crate::tools::describe(&call.name, input), state } });
    }

    /// Make a tool call visible on the canvas: the nodes it read or changed flash, the agent's
    /// cursor goes there, and the frames it changed glow while it works.
    fn show_agent_action(&mut self, agent: &str, name: &str, input: &serde_json::Value, r: &Result<serde_json::Value, String>, now: f64) {
        use crate::agentfx::Touch;
        let Ok(v) = r else {
            self.agent_poke(agent, now);
            return;
        };
        let ids_in = |v: &serde_json::Value, list: &str| -> Vec<String> {
            v.get(list).and_then(|l| l.as_array()).map(|a| a.iter().filter_map(|e| e.get("id").and_then(|i| i.as_str()).or_else(|| e.as_str()).map(String::from)).collect()).unwrap_or_default()
        };
        let one = |k: &str| input.get(k).and_then(|i| i.as_str()).map(|s| vec![s.to_string()]).unwrap_or_default();
        let (ids, touch) = match name {
            "insert_nodes" => (ids_in(v, "inserted"), Touch::Insert),
            "update_nodes" => (ids_in(v, "updated"), Touch::Change),
            "copy_nodes" => (ids_in(v, "copies"), Touch::Insert),
            "move_node" => (one("id"), Touch::Change),
            "generate_image" => {
                let mut ids = one("id");
                ids.extend(one("node_id"));
                (ids, Touch::Change)
            }
            "get_nodes" => {
                let ids = ids_in(input, "ids");
                let ids = if ids.is_empty() { self.doc.children().iter().map(|n| doc::node_id(n).to_string()).collect() } else { ids };
                (ids, Touch::Read)
            }
            "select_nodes" | "view_nodes" => (ids_in(input, "ids"), Touch::Read),
            _ => (vec![], Touch::Read),
        };
        if ids.is_empty() {
            self.agent_poke(agent, now);
        } else {
            self.agent_touched(agent, &ids, touch, now);
        }
    }
}

#[cfg(test)]
mod error_tests {
    use super::error_summary;

    #[test]
    fn errors_are_one_short_line_in_the_chat() {
        let long = "Claude Code stopped (exit status: 1). error: unknown option '- Remove essa mensagem\n\nThe editor's state…";
        assert_eq!(error_summary(long), "Claude Code stopped (exit status: 1).");
        assert_eq!(error_summary("Rate limited"), "Rate limited");
        let wordy = "x".repeat(400);
        assert_eq!(error_summary(&wordy).chars().count(), 141);
        assert_eq!(error_summary("\n  \nSecond line first\nmore"), "Second line first");
    }
}

