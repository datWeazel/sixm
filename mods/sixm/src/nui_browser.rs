//! Mod endpoint: an owned helper process renders the UI; no WebView/COM callbacks survive mod unload.
#[path = "nui_composition.rs"]
mod composition;
#[path = "../../../crates/sixm-nui-host/src/wire.rs"]
mod wire;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::os::windows::process::CommandExt;
use std::{
    collections::BTreeMap,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
    thread::{self, JoinHandle},
};
pub(crate) use wire::STAGE_VIEW;

#[derive(Debug)]
pub enum Event {
    ReleaseFocus,
    Ready {
        resource: String,
        generation: u64,
        /// The helper captures the page and hands it input (see `nui_input`);
        /// `None` where the page is not the helper's.
        capture: Option<bool>,
    },
    Callback {
        resource: String,
        generation: u64,
        id: u64,
        route: String,
        data: Value,
    },
    Error {
        resource: String,
        generation: u64,
        message: String,
    },
    Exited {
        message: String,
    },
    /// The helper can take pages: in its shared view (`ok`), or else in a view each.
    Stage {
        ok: bool,
        message: String,
        capture: bool,
    },
}

pub struct Browser {
    child: Child,
    tx: Option<SyncSender<Value>>,
    rx: Receiver<Event>,
    threads: Vec<JoinHandle<()>>,
    exited: bool,
    comp: Option<composition::Pane>,
    try_comp: bool,
    comp_fallback: Option<Value>,
}
impl Browser {
    /// `shared`: resource pages in one shared view; else a view each, as before.
    pub fn start(exe: &Path, shared: bool) -> Result<Self, String> {
        if !exe.is_absolute() || !exe.is_file() {
            return Err("verified NUI helper missing".into());
        }
        let mut command = Command::new(exe);
        command
            .arg("--game-pid")
            .arg(std::process::id().to_string());
        if !shared {
            command.arg("--no-stage");
        }
        let mut child = command
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut out = child.stdout.take().expect("stdout piped");
        let mut input = child.stdin.take().expect("stdin piped");
        let (tx, commands) = mpsc::sync_channel::<Value>(32);
        let (events, rx) = mpsc::sync_channel(128);
        let writer = thread::spawn(move || {
            while let Ok(v) = commands.recv() {
                if wire::write_frame(&mut input, &v, wire::MAX_FRAME).is_err() {
                    break;
                }
            }
        });
        let reader = thread::spawn(move || {
            while let Ok(v) = wire::read_event(&mut out) {
                let Some(kind) = v["op"].as_str() else {
                    continue;
                };
                let resource = v["name"].as_str().unwrap_or("").to_owned();
                let generation = v["gen"].as_u64().unwrap_or(0);
                let ev = match kind {
                    "fatal" => Event::Exited {
                        message: v["message"]
                            .as_str()
                            .unwrap_or("Browser helper could not start")
                            .to_owned(),
                    },
                    "release_focus" => Event::ReleaseFocus,
                    "stage" => {
                        crate::nui_frames::stage(v["ok"] == true, generation);
                        Event::Stage {
                            ok: v["ok"] == true,
                            message: v["message"]
                                .as_str()
                                .unwrap_or("")
                                .chars()
                                .take(200)
                                .collect(),
                            capture: v["capture"] == true,
                        }
                    }
                    "frame" => {
                        if v["hidden"] == true {
                            crate::nui_frames::hidden(&resource, generation);
                        } else if let Some(png) = v["png"].as_str()
                            && let Ok(bytes) = STANDARD.decode(png)
                        {
                            let at = |i: usize| v["at"][i].as_i64().unwrap_or(0) as i32;
                            crate::nui_frames::put(&resource, generation, (at(0), at(1)), &bytes);
                        }
                        continue;
                    }
                    "ready" => Event::Ready {
                        resource,
                        generation,
                        capture: capture_of(&v),
                    },
                    "call" => {
                        let (Some(id), Some(route)) = (v["id"].as_u64(), v["route"].as_str())
                        else {
                            continue;
                        };
                        if !wire::route_ok(route) {
                            continue;
                        }
                        Event::Callback {
                            resource,
                            generation,
                            id,
                            route: route.to_owned(),
                            data: v["data"].clone(),
                        }
                    }
                    "error" => Event::Error {
                        resource,
                        generation,
                        message: v["message"].as_str().unwrap_or("browser error").to_owned(),
                    },
                    _ => continue,
                };
                if events.send(ev).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            tx: Some(tx),
            rx,
            threads: vec![writer, reader],
            exited: false,
            comp: None,
            try_comp: composition::Pane::enabled(),
            comp_fallback: None,
        })
    }
    fn send(&self, v: Value) -> Result<(), String> {
        if let Some(comp) = self.comp.as_ref() {
            if v["name"] == crate::directory::OWNER {
                return comp.send(&v);
            }
            if v["op"] == "suspend" {
                comp.send(&v)?;
            }
        }
        self.send_helper(v)
    }
    fn send_helper(&self, v: Value) -> Result<(), String> {
        self.tx
            .as_ref()
            .ok_or("browser closed")?
            .try_send(v)
            .map_err(|e| match e {
                TrySendError::Full(_) => "browser queue full".into(),
                _ => "browser closed".into(),
            })
    }
    /// Loads a page: system panes in a view of their own, resource pages in the
    /// helper's shared view, shown or hidden and placed as last asked.
    #[allow(clippy::too_many_arguments)]
    pub fn mount(
        &mut self,
        name: &str,
        generation: u64,
        entry: &str,
        files: &BTreeMap<String, Vec<u8>>,
        visible: bool,
        rect: Option<[f64; 4]>,
        pinned: bool,
    ) -> Result<(), String> {
        if !wire::name_ok(name)
            || !wire::path_ok(entry)
            || !files.contains_key(entry)
            || files.len() > 512
            || files.keys().any(|k| !wire::path_ok(k))
            || files.values().map(Vec::len).sum::<usize>() > 8 * 1024 * 1024
        {
            return Err("invalid or oversized NUI asset bundle".into());
        }
        crate::nui_frames::mounted(name, generation);
        if name == crate::directory::OWNER && self.try_comp {
            self.try_comp = false;
            if let Ok(pane) = composition::Pane::start(generation, files) {
                self.comp = Some(pane);
            }
        }
        let files = files
            .iter()
            .map(|(k, v)| (k.clone(), STANDARD.encode(v)))
            .collect::<BTreeMap<_, _>>();
        let hidden = !visible || matches!(name, crate::directory::OWNER | "sixm-system-console");
        let mount = json!({"op":"mount","name":name,"hidden":hidden,"gen":generation,"entry":entry,
            "files":files,"rect":rect,"pinned":pinned});
        if name == crate::directory::OWNER && self.comp.is_some() {
            self.comp_fallback = Some(mount);
            Ok(())
        } else {
            self.send_helper(mount)
        }
    }
    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        if name == crate::directory::OWNER && self.comp.take().is_some() {
            self.comp_fallback = None;
            return Ok(());
        }
        crate::nui_frames::forget(name);
        self.send(json!({"op":"remove","name":name}))
    }
    pub fn message(&self, name: &str, data: &Value) -> Result<(), String> {
        if data.to_string().len() > 32768 {
            return Err("message too large".into());
        }
        self.send(json!({"op":"msg","name":name,"data":data}))
    }
    /// Input for a captured view (`name` is a page's or the stage's).
    pub fn input(
        &self,
        name: &str,
        generation: u64,
        events: &[crate::nui_input::InputEvent],
    ) -> Result<(), String> {
        let events: Vec<Value> = events.iter().map(|e| e.to_value()).collect();
        self.send(json!({"op":"input","name":name,"gen":generation,"events":events}))
    }
    pub fn focus(&self, name: &str, keyboard: bool, cursor: bool) -> Result<(), String> {
        self.send(json!({"op":"focus","name":name,"key":keyboard,"cursor":cursor}))
    }
    pub fn visibility(&self, name: &str, visible: bool) -> Result<(), String> {
        self.send(json!({"op":"visibility","name":name,"value":visible}))
    }
    pub fn rect(&self, name: &str, value: Option<[f64; 4]>, pinned: bool) -> Result<(), String> {
        self.send(json!({"op":"rect","name":name,"value":value,"pinned":pinned}))
    }
    pub fn suspend(&self, value: bool) -> Result<(), String> {
        self.send(json!({"op":"suspend","value":value}))
    }
    pub fn reply(&self, name: &str, generation: u64, id: u64, data: &Value) -> Result<(), String> {
        if data.to_string().len() > 32768 {
            return Err("reply too large".into());
        }
        self.send(json!({"op":"reply","name":name,"gen":generation,"id":id,"data":data}))
    }
    fn comp_error(&mut self, resource: String, generation: u64, message: String) -> Option<Event> {
        if let Some(mount) = self.comp_fallback.take() {
            drop(self.comp.take());
            if self.send_helper(mount).is_ok() {
                return None;
            }
        }
        Some(Event::Error {
            resource,
            generation,
            message,
        })
    }
    pub fn directory_is_composed(&self) -> bool {
        self.comp.is_some() && self.comp_fallback.is_none()
    }
    pub fn poll(&mut self) -> Option<Event> {
        if let Some(pane) = self.comp.as_mut() {
            let generation = pane.generation;
            let resource = crate::directory::OWNER.to_owned();
            match pane.poll() {
                Ok(Some(v)) => match v["op"].as_str() {
                    Some("ready") => {
                        self.comp_fallback = None;
                        return Some(Event::Ready {
                            resource,
                            generation,
                            capture: None,
                        });
                    }
                    Some("call") => {
                        if let (Some(id), Some(route)) = (v["id"].as_u64(), v["route"].as_str()) {
                            return Some(Event::Callback {
                                resource,
                                generation,
                                id,
                                route: route.to_owned(),
                                data: v["data"].clone(),
                            });
                        }
                    }
                    Some("error") => {
                        let message = v["message"]
                            .as_str()
                            .unwrap_or("Composition browser failed")
                            .to_owned();
                        return self.comp_error(resource, generation, message);
                    }
                    _ => {}
                },
                Err(message) => return self.comp_error(resource, generation, message),
                _ => {}
            }
        }
        if let Ok(ev) = self.rx.try_recv() {
            return Some(ev);
        }
        if !self.exited && self.child.try_wait().map_or(true, |s| s.is_some()) {
            self.exited = true;
            return Some(Event::Exited {
                message: "NUI browser host exited".into(),
            });
        }
        None
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        crate::nui_frames::clear();
        drop(self.comp.take());
        let _ = self.tx.take();
        let (_, discard) = mpsc::sync_channel(1);
        drop(std::mem::replace(&mut self.rx, discard));
        let _ = self.child.kill();
        let _ = self.child.wait();
        for th in self.threads.drain(..) {
            let _ = th.join();
        }
    }
}

/// Whether the helper captures, where an event says so: a page in the shared
/// view says nothing of it, the shared view itself does.
fn capture_of(v: &Value) -> Option<bool> {
    v["capture"].as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ready_page_says_nothing_of_capture_unless_it_does() {
        assert_eq!(capture_of(&json!({"op":"ready","name":"chat","gen":1})), None);
        assert_eq!(capture_of(&json!({"op":"ready","capture":true})), Some(true));
        assert_eq!(capture_of(&json!({"op":"ready","capture":false})), Some(false));
    }
}
