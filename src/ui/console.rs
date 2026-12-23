use super::{jobs, App, Page};
use crate::{
    commands::{Args, Permissions},
    mcp,
};
use eframe::egui::{self, Ui};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    input: String,
    job: Option<jobs::Job<Value>>,
    output: Option<Value>,
    error: Option<String>,
    connection: Option<mcp::Connection>,
    permissions: Permissions,
    connection_error: Option<String>,
    checked: Option<Instant>,
    request: Option<Request>,
    approval: Option<jobs::Job<Value>>,
    approval_result: Option<Value>,
    approval_error: Option<String>,
}

#[derive(Clone)]
struct Request {
    id: i64,
    operation: String,
    args: Value,
}

impl State {
    pub(super) fn busy(&self) -> bool {
        self.connection.is_some() || self.job.is_some() || self.approval.is_some()
    }
}

impl App {
    pub fn show_console(&mut self, ui: &mut Ui) {
        let state = &mut self.console;
        ui.heading("Command Console");
        ui.label("Enter a command followed by optional JSON arguments.");
        let busy = jobs::poll(&mut state.job, &mut state.output, &mut state.error);
        let input = ui.add(
            egui::TextEdit::singleline(&mut state.input)
                .desired_width(f32::INFINITY)
                .hint_text(r#"company.list {"query":"Example","fields":["id","name"]}"#),
        );
        let mut run = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            run |= ui
                .add_enabled(
                    !busy && !state.input.trim().is_empty(),
                    egui::Button::new("Run"),
                )
                .clicked();
            if ui.add_enabled(!busy, egui::Button::new("Help")).clicked() {
                state.input = "help".into();
                run = true;
            }
            if busy {
                ui.spinner();
            }
        });
        if run && !busy {
            let parsed = parse_line(&state.input);
            state.output = None;
            state.error = None;
            match parsed {
                Ok((command, args)) => {
                    let service = self.command_service.clone();
                    state.job = Some(jobs::spawn(&self.ctx, move |_| {
                        service.execute(&command, args, Permissions::DESKTOP)
                    }));
                }
                Err(error) => state.error = Some(error.to_string()),
            }
        }
        ui.separator();
        ui.heading("AI connection");
        if let Some(connection) = &state.connection {
            ui.horizontal_wrapped(|ui| {
                ui.monospace(connection.endpoint());
                if ui.button("Copy endpoint").clicked() {
                    ui.ctx().copy_text(connection.endpoint());
                }
                if ui.button("Copy connection token").clicked() {
                    ui.ctx().copy_text(connection.token().into());
                }
            });
            ui.label("Use the token as a Bearer credential in your MCP client.");
            if ui.button("Disconnect MCP").clicked() {
                state.connection = None;
                crate::logging::event("mcp", "disconnected", true, None, None);
            }
        } else {
            ui.checkbox(
                &mut state.permissions.contacts,
                "Allow contact details, notes and shipment descriptions",
            );
            ui.checkbox(&mut state.permissions.logs, "Allow local logs");
            ui.add_enabled_ui(state.permissions.contacts && state.permissions.logs, |ui| {
                ui.checkbox(
                    &mut state.permissions.controls,
                    "Allow reading visible controls and requesting UI actions",
                );
            });
            if ui.button("Start local MCP connection").clicked() {
                match mcp::Connection::start(self.command_service.clone(), state.permissions) {
                    Ok(connection) => {
                        state.connection = Some(connection);
                        state.connection_error = None;
                        crate::logging::event("mcp", "connected", true, None, None);
                    }
                    Err(error) => state.connection_error = Some(error.to_string()),
                }
            }
        }
        if let Some(error) = &state.connection_error {
            ui.colored_label(egui::Color32::DARK_RED, error);
        }
        ui.separator();
        if let Some(error) = &state.error {
            ui.colored_label(egui::Color32::DARK_RED, error);
        }
        if let Some(output) = &state.output {
            let formatted = serde_json::to_string_pretty(output).unwrap_or_default();
            if ui.button("Copy result").clicked() {
                ui.ctx().copy_text(formatted.clone());
            }
            egui::ScrollArea::both().show(ui, |ui| {
                ui.monospace(formatted.chars().take(60000).collect::<String>());
            });
        }
    }

    pub fn poll_command_approvals(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(Duration::from_secs(1));
        let state = &mut self.console;
        let busy = jobs::poll(
            &mut state.approval,
            &mut state.approval_result,
            &mut state.approval_error,
        );
        if let Some(result) = state.approval_result.take() {
            state.output = Some(result);
            self.desk.refresh_rows();
            self.crm.dirty = true;
            self.data_changed();
        }
        if let Some(error) = self.console.approval_error.take() {
            self.toast(error);
        }
        if busy {
            return;
        }
        if self
            .console
            .checked
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
        {
            self.console.checked = Some(Instant::now());
            self.console.request=self.db.conn.query_row(
                "SELECT id, action, payload FROM agent_requests WHERE decision='pending' AND created>unixepoch()-600 ORDER BY id LIMIT 1",
                [],|row| {
                    let payload:String=row.get(2)?;
                    Ok(Request{id:row.get(0)?,operation:row.get(1)?,
                        args:serde_json::from_str(&payload).unwrap_or_else(|_|json!({"legacy_type":payload}))})
                }).optional().unwrap_or_default();
        }
        let Some(request) = self.console.request.clone() else {
            return;
        };
        let mut decision = None;
        egui::Window::new("Trade Data approval")
            .collapsible(false)
            .default_width(460.)
            .show(ctx, |ui| {
                ui.heading(&request.operation);
                if matches!(
                    request.operation.as_str(),
                    "desktop.collection_start" | "collection start"
                ) && request.args.get("search").is_none()
                {
                    ui.label("Run the search currently entered on the Collect screen.");
                    ui.monospace(
                        serde_json::to_string_pretty(&self.collect.params).unwrap_or_default(),
                    );
                } else if request.operation == "control.perform" {
                    ui.label(
                        request.args["label"]
                            .as_str()
                            .unwrap_or("Use a Trade Data control"),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(280.)
                        .show(ui, |ui| {
                            ui.monospace(
                                serde_json::to_string_pretty(&request.args).unwrap_or_default(),
                            );
                        });
                }
                ui.horizontal(|ui| {
                    if ui.button("Approve").clicked() {
                        decision = Some(true);
                    }
                    if ui.button("Deny").clicked() {
                        decision = Some(false);
                    }
                });
            });
        let Some(approved) = decision else {
            return;
        };
        self.console.request = None;
        let state = if approved { "applying" } else { "denied" };
        if self.db.conn.execute("UPDATE agent_requests SET decision=? WHERE id=? AND decision='pending' AND created>unixepoch()-600",
            params![state,request.id]).ok()!=Some(1){return;}
        if !approved {
            crate::logging::event("mcp", "action_denied", true, None, None);
            return;
        }
        if request.operation.starts_with("desktop.")
            || ["export", "collection start", "collection stop"]
                .contains(&request.operation.as_str())
        {
            let result = self.perform_desktop(&request.operation, request.args);
            let outcome = if result.is_ok() { "applied" } else { "failed" };
            let _ = self.db.conn.execute(
                "UPDATE agent_requests SET decision=? WHERE id=?",
                params![outcome, request.id],
            );
            crate::logging::event("mcp", "action_applied", result.is_ok(), None, None);
            if let Err(error) = result {
                self.toast(error.to_string());
            }
        } else {
            let service = self.command_service.clone();
            self.console.approval = Some(jobs::spawn(&self.ctx, move |db| {
                let result = service.apply_approved(&request.operation, db, request.args);
                let outcome = if result.is_ok() { "applied" } else { "failed" };
                db.conn.execute(
                    "UPDATE agent_requests SET decision=? WHERE id=?",
                    params![outcome, request.id],
                )?;
                crate::logging::event("mcp", "action_applied", result.is_ok(), None, None);
                result
            }));
        }
    }

    fn perform_desktop(&mut self, operation: &str, arguments: Value) -> anyhow::Result<()> {
        use anyhow::{ensure, Context};
        let args = Args::new(&arguments)?;
        match operation {
            "desktop.collection_start" | "collection start" => {
                ensure!(
                    !self.collect.running() && self.collect.manual.is_none(),
                    "Collection is already open"
                );
                let search: crate::scraper::SearchParams = args
                    .get("search")?
                    .unwrap_or_else(|| self.collect.params.clone());
                ensure!(
                    [
                        &search.product,
                        &search.hs_code,
                        &search.importer,
                        &search.exporter,
                        &search.importer_country,
                        &search.exporter_country
                    ]
                    .iter()
                    .any(|value| !value.trim().is_empty()),
                    "Enter at least one collection filter"
                );
                ensure!(
                    matches!(search.trade_type.as_str(), "Import" | "Export"),
                    "Invalid search type"
                );
                self.start_run(None, search);
                self.page = Page::Collect;
            }
            "desktop.collection_resume" => {
                ensure!(
                    !self.collect.running() && self.collect.manual.is_none(),
                    "Collection is already open"
                );
                let id = args.id("id")?;
                let search = self
                    .db
                    .list_searches()?
                    .into_iter()
                    .find(|item| item.id == id && item.status != "done")
                    .context("Unfinished search not found")?;
                self.start_run(
                    Some((id, search.pages_done.try_into()?)),
                    serde_json::from_str(&search.params_json)?,
                );
                self.page = Page::Collect;
            }
            "desktop.collection_stop" | "collection stop" => {
                let run = self.collect.run.as_ref().context("Collection is idle")?;
                run.tx.send(crate::scraper::Cmd::Stop)?;
            }
            "desktop.export" | "export" => {
                let scope = args.text_or("scope", args.text_or("legacy_type", "opportunity")?)?;
                ensure!(
                    matches!(scope, "opportunity" | "lead"),
                    "Invalid export scope"
                );
                let ids = args.get::<Vec<i64>>("ids")?.unwrap_or_default();
                ensure!(
                    ids.len() <= 100 && ids.iter().all(|id| *id > 0),
                    "Invalid export selection"
                );
                self.export_directory(scope == "lead", &ids);
            }
            "desktop.report" => self.page = Page::Report,
            "desktop.backup" | "desktop.restore" => self.page = Page::Settings,
            "desktop.open" => {
                let page = args.required("page")?;
                self.page = super::NAV
                    .iter()
                    .flat_map(|(_, pages)| pages.iter())
                    .find(|(_, _, label)| label.eq_ignore_ascii_case(page))
                    .map(|(page, _, _)| *page)
                    .context("Unknown screen")?;
            }
            _ => anyhow::bail!("Unknown desktop action"),
        }
        Ok(())
    }
}

pub fn parse_line(line: &str) -> anyhow::Result<(String, Value)> {
    let line = line.trim();
    let index = line.find(char::is_whitespace).unwrap_or(line.len());
    let command = &line[..index];
    anyhow::ensure!(
        !command.is_empty() && command.len() <= 80,
        "Enter a command"
    );
    let rest = line[index..].trim();
    anyhow::ensure!(rest.len() <= 64 * 1024, "Command is too large");
    let args = if rest.is_empty() {
        json!({})
    } else {
        serde_json::from_str(rest)?
    };
    Args::new(&args)?;
    Ok((command.to_owned(), args))
}

#[test]
fn parses_commands_and_json_without_shell_interpretation() {
    let (name, arguments) = parse_line(r#"record.list {"sort":"Amount","order":"asc"}"#).unwrap();
    assert_eq!(name, "record.list");
    assert_eq!(arguments["sort"], "Amount");
    assert!(parse_line("record.list --sort Amount").is_err());
    assert!(parse_line("record.list []").is_err());
}
