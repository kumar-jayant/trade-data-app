//! Accessibility access to this application's own window.
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

enum Request {
    Inspect {
        offset: usize,
        limit: usize,
        response: mpsc::Sender<Result<Value>>,
    },
    Prepare {
        id: String,
        action: String,
        value: String,
        response: mpsc::Sender<Result<Prepared>>,
    },
    Perform {
        id: String,
        response: mpsc::Sender<Result<()>>,
    },
}

pub struct Prepared {
    pub id: String,
    pub label: String,
}

#[derive(Clone)]
pub struct Controls(SyncSender<Request>);

impl Controls {
    pub fn attach(window: isize) -> Option<Self> {
        #[cfg(windows)]
        {
            let (tx, rx) = mpsc::sync_channel(8);
            std::thread::Builder::new()
                .name("trade-app-controls".into())
                .spawn(move || windows_impl::run(window, rx))
                .ok()?;
            Some(Self(tx))
        }
        #[cfg(not(windows))]
        {
            let _ = window;
            None
        }
    }

    fn request<T>(&self, request: impl FnOnce(mpsc::Sender<Result<T>>) -> Request) -> Result<T> {
        let (tx, rx) = mpsc::channel();
        self.0
            .try_send(request(tx))
            .ok()
            .context("App controls are unavailable or busy")?;
        rx.recv_timeout(Duration::from_secs(8))
            .context("App controls did not respond")?
    }

    pub fn inspect(&self, offset: usize, limit: usize) -> Result<Value> {
        self.request(|response| Request::Inspect {
            offset,
            limit,
            response,
        })
    }

    pub fn prepare(&self, id: String, action: String, value: String) -> Result<Prepared> {
        ensure!(
            id.len() <= 64 && value.len() <= 2048,
            "Control request is too large"
        );
        ensure!(
            [
                "invoke",
                "toggle",
                "select",
                "expand",
                "collapse",
                "set_value",
                "scroll_up",
                "scroll_down",
                "scroll_left",
                "scroll_right"
            ]
            .contains(&action.as_str()),
            "Unknown control action"
        );
        self.request(|response| Request::Prepare {
            id,
            action,
            value,
            response,
        })
    }

    pub fn perform(&self, id: String) -> Result<()> {
        self.request(|response| Request::Perform { id, response })
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::time::Instant;
    use windows::{
        core::PCWSTR,
        Win32::{
            Foundation::HWND,
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED,
            },
            UI::Accessibility::*,
        },
    };

    const MAX_CONTROLS: usize = 5000;
    const MAX_PREPARED: usize = 8;
    const EXPIRY: Duration = Duration::from_secs(120);

    struct Control {
        element: IUIAutomationElement,
        name: String,
        actions: Vec<&'static str>,
        value: Option<String>,
        role: String,
        depth: usize,
    }

    struct Pending {
        created: Instant,
        control: IUIAutomationElement,
        name: String,
        action: String,
        value: String,
    }

    pub fn run(window: isize, rx: mpsc::Receiver<Request>) {
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
            return;
        }
        {
            if let Ok(client) = unsafe {
                CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            } {
                operate(client, HWND(window as _), rx);
            }
        }
        unsafe { CoUninitialize() };
    }

    fn operate(client: IUIAutomation, window: HWND, rx: mpsc::Receiver<Request>) {
        let mut controls = Vec::new();
        let mut epoch = String::new();
        let mut pending = HashMap::<String, Pending>::new();
        while let Ok(request) = rx.recv() {
            pending.retain(|_, action| action.created.elapsed() < EXPIRY);
            match request {
                Request::Inspect {
                    offset,
                    limit,
                    response,
                } => {
                    let result = (|| {
                        if offset == 0 || controls.is_empty() {
                            controls = snapshot(&client, window)?;
                            epoch = format!("{:016x}", rand::random::<u64>());
                        }
                        let rows: Vec<Value> = controls
                            .iter()
                            .enumerate()
                            .skip(offset)
                            .take(limit)
                            .map(|(i, c)| {
                                json!({"id":format!("{epoch}:{i}"),"label":c.name,"role":c.role,
                                "value":c.value,"actions":c.actions,"depth":c.depth})
                            })
                            .collect();
                        Ok(
                            json!({"items":rows,"next_offset":(offset+rows.len()<controls.len()).then_some(offset+rows.len())}),
                        )
                    })();
                    let _ = response.send(result);
                }
                Request::Prepare {
                    id,
                    action,
                    value,
                    response,
                } => {
                    let result = (|| {
                        ensure!(
                            pending.len() < MAX_PREPARED,
                            "Too many control actions awaiting approval"
                        );
                        let (stamp, index) =
                            id.split_once(':').context("Read the controls again")?;
                        ensure!(stamp == epoch, "Read the controls again");
                        let control = controls
                            .get(index.parse::<usize>()?)
                            .context("Unknown control")?;
                        ensure!(
                            control.actions.contains(&action.as_str()),
                            "This control does not support that action"
                        );
                        let id = format!("{:032x}", rand::random::<u128>());
                        let label = format!(
                            "{} · {}{}",
                            action,
                            control.name,
                            if value.is_empty() {
                                String::new()
                            } else {
                                format!(" · {value}")
                            }
                        );
                        pending.insert(
                            id.clone(),
                            Pending {
                                created: Instant::now(),
                                control: control.element.clone(),
                                name: control.name.clone(),
                                action,
                                value,
                            },
                        );
                        Ok(Prepared { id, label })
                    })();
                    let _ = response.send(result);
                }
                Request::Perform { id, response } => {
                    let result = pending
                        .remove(&id)
                        .context("Control approval expired")
                        .and_then(perform);
                    let _ = response.send(result);
                }
            }
        }
    }

    fn snapshot(client: &IUIAutomation, window: HWND) -> Result<Vec<Control>> {
        unsafe {
            let root = client.ElementFromHandle(window)?;
            ensure!(
                root.CurrentProcessId()? == std::process::id() as i32,
                "Trade Data window changed"
            );
            let walker = client.ControlViewWalker()?;
            let mut stack = vec![(root, 0, false)];
            let mut output = Vec::new();
            while let Some((element, depth, siblings)) = stack.pop() {
                if output.len() >= MAX_CONTROLS {
                    break;
                }
                if siblings {
                    if let Ok(sibling) = walker.GetNextSiblingElement(&element) {
                        stack.push((sibling, depth, true));
                    }
                }
                if element.CurrentProcessId().ok() != Some(std::process::id() as i32) {
                    continue;
                }
                if depth < 40 {
                    if let Ok(child) = walker.GetFirstChildElement(&element) {
                        stack.push((child, depth + 1, true));
                    }
                }
                if element
                    .CurrentIsPassword()
                    .map(|v| v.as_bool())
                    .unwrap_or(true)
                {
                    continue;
                }
                let name: String = element
                    .CurrentName()
                    .map(|v| v.to_string())
                    .unwrap_or_default()
                    .chars()
                    .take(250)
                    .collect();
                let role = element
                    .CurrentLocalizedControlType()
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let value = element
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok()
                    .and_then(|pattern| pattern.CurrentValue().ok())
                    .map(|v| v.to_string().chars().take(250).collect());
                let mut actions = Vec::new();
                if element.CurrentIsEnabled().is_ok_and(|v| v.as_bool()) {
                    if element
                        .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                        .is_ok()
                    {
                        actions.push("invoke");
                    }
                    if element
                        .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                        .is_ok()
                    {
                        actions.push("toggle");
                    }
                    if element
                        .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                            UIA_SelectionItemPatternId,
                        )
                        .is_ok()
                    {
                        actions.push("select");
                    }
                    if element
                        .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                            UIA_ExpandCollapsePatternId,
                        )
                        .is_ok()
                    {
                        actions.extend(["expand", "collapse"]);
                    }
                    if value.is_some() {
                        actions.push("set_value");
                    }
                    if element
                        .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
                        .is_ok()
                    {
                        actions.extend(["scroll_up", "scroll_down", "scroll_left", "scroll_right"]);
                    }
                }
                if !name.is_empty() || value.is_some() || !actions.is_empty() {
                    output.push(Control {
                        element,
                        name,
                        actions,
                        value,
                        role,
                        depth,
                    });
                }
            }
            Ok(output)
        }
    }

    fn perform(pending: Pending) -> Result<()> {
        unsafe {
            let e = pending.control;
            let name: String = e.CurrentName()?.to_string().chars().take(250).collect();
            ensure!(
                e.CurrentProcessId()? == std::process::id() as i32
                    && name == pending.name
                    && e.CurrentIsEnabled()?.as_bool()
                    && !e.CurrentIsPassword()?.as_bool(),
                "The control changed before approval"
            );
            match pending.action.as_str() {
                "invoke" => e
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
                    .Invoke()?,
                "toggle" => e
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)?
                    .Toggle()?,
                "select" => e
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    )?
                    .Select()?,
                "expand" => e
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )?
                    .Expand()?,
                "collapse" => e
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )?
                    .Collapse()?,
                "set_value" => {
                    let value: Vec<u16> = pending.value.encode_utf16().chain([0]).collect();
                    ensure!(!pending.value.contains('\0'), "Invalid control value");
                    e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)?
                        .SetValue(PCWSTR(value.as_ptr()))?;
                }
                action => {
                    let (horizontal, vertical) = match action {
                        "scroll_up" => (ScrollAmount_NoAmount, ScrollAmount_SmallDecrement),
                        "scroll_down" => (ScrollAmount_NoAmount, ScrollAmount_SmallIncrement),
                        "scroll_left" => (ScrollAmount_SmallDecrement, ScrollAmount_NoAmount),
                        "scroll_right" => (ScrollAmount_SmallIncrement, ScrollAmount_NoAmount),
                        _ => anyhow::bail!("Unknown control action"),
                    };
                    e.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)?
                        .Scroll(horizontal, vertical)?;
                }
            }
        }
        Ok(())
    }
}
