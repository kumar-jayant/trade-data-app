use super::{jobs, App};
use crate::{detail_contacts, logging};
use eframe::egui::{self, Ui};
use std::collections::BTreeSet;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};

#[derive(Default)]
pub struct DetailReview {
    scope: detail_contacts::Scope,
    job: Option<jobs::Job<String>>,
    notice: Option<String>,
    error: Option<String>,
    candidates: Option<Vec<detail_contacts::Candidate>>,
    after: i64,
    selected: BTreeSet<i64>,
    status: Option<&'static str>,
    expanded: Option<i64>,
    bulk: Option<(Vec<(i64, Option<i64>)>, usize)>,
    scan_cancel: Arc<AtomicBool>,
    scan_progress: Arc<AtomicUsize>,
    edit_value: String,
    company_search: String,
    company_matches: Vec<(i64, String)>,
    owner: Option<(i64, String)>,
    person: i64,
    new_person: String,
}

impl DetailReview {
    pub(super) fn set_scope(&mut self, scope: detail_contacts::Scope) {
        self.scope = scope;
        self.after = 0;
        self.candidates = None;
        self.expanded = None;
        self.bulk = None;
        self.status = None;
    }
}

impl Drop for DetailReview {
    fn drop(&mut self) {
        self.scan_cancel.store(true, Ordering::Relaxed);
    }
}

impl App {
    pub fn show_detail_review(&mut self, ui: &mut Ui) {
        let state = &mut self.detail_review;
        let was_busy = state.job.is_some();
        let busy = jobs::poll(&mut state.job, &mut state.notice, &mut state.error);
        let scope = match state.scope {
            detail_contacts::Scope::Record(id) => Some(crate::db::record_code(id)),
            detail_contacts::Scope::Company(id) => Some(format!("Company #{id}")),
            detail_contacts::Scope::All => None,
        };
        if let Some(scope) = scope {
            ui.horizontal(|ui| {
                ui.label(scope);
                if ui.button("Show all shipments").clicked() {
                    state.set_scope(detail_contacts::Scope::All);
                }
            });
        }
        if was_busy && !busy {
            state.candidates = None;
        }
        ui.horizontal_wrapped(|ui| {
            for (label, restart) in [("Scan existing records", false), ("Rescan records", true)] {
                if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                    state.notice = None;
                    let ctx = self.ctx.clone();
                    let cancel = Arc::clone(&state.scan_cancel);
                    let progress = Arc::clone(&state.scan_progress);
                    cancel.store(false, Ordering::Relaxed);
                    progress.store(0, Ordering::Relaxed);
                    state.job = Some(jobs::spawn(&ctx, move |db| {
                        let start = std::time::Instant::now();
                        logging::event("contacts", "detail_scan_started", true, None, None);
                        let mut restart = restart;
                        let mut added = 0;
                        let result = (|| {
                            while !cancel.load(Ordering::Relaxed) {
                                let (count, done) = detail_contacts::backfill(db, 500, restart)?;
                                added += count;
                                progress.store(added, Ordering::Relaxed);
                                restart = false;
                                if done {
                                    break;
                                }
                            }
                            Ok(format!(
                                "{added} new candidates{}",
                                if cancel.load(Ordering::Relaxed) {
                                    " · Scan paused"
                                } else {
                                    ""
                                }
                            ))
                        })();
                        logging::timed_event(
                            "contacts",
                            "detail_scan_completed",
                            result.is_ok(),
                            Some(added),
                            Some(start.elapsed()),
                            None,
                        );
                        result
                    }));
                }
            }
            if ui.button("Refresh").clicked() {
                state.candidates = None;
            }
            if busy {
                ui.spinner();
                ui.label(format!(
                    "{} new candidates",
                    state.scan_progress.load(Ordering::Relaxed)
                ));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(400));
                if ui.button("Pause scan").clicked() {
                    state.scan_cancel.store(true, Ordering::Relaxed);
                }
            }
        });
        ui.horizontal(|ui| {
            for (label, key) in [
                ("Pending", "pending"),
                ("Approved", "approved"),
                ("Rejected", "rejected"),
            ] {
                if ui
                    .selectable_label(state.status.unwrap_or("pending") == key, label)
                    .clicked()
                {
                    state.status = Some(key);
                    state.after = 0;
                    state.candidates = None;
                    state.bulk = None;
                }
            }
        });
        if let Some(n) = &state.notice {
            ui.label(n);
        }
        if let Some(e) = &state.error {
            ui.colored_label(egui::Color32::DARK_RED, e);
        }
        if state.candidates.is_none() {
            match detail_contacts::candidates(
                &self.db,
                state.after,
                state.status.unwrap_or("pending"),
                state.scope,
            ) {
                Ok(candidates) => state.candidates = Some(candidates),
                Err(_) => {
                    ui.label("DETAIL_READ: Try refreshing the candidate list.");
                    return;
                }
            }
            state.selected.clear();
        }
        let data = state.candidates.as_ref().unwrap();
        let mut decisions = Vec::new();
        let mut undo = None;
        let mut record = None;
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    state.status.unwrap_or("pending") == "pending",
                    egui::Button::new("Select page"),
                )
                .clicked()
            {
                state.selected = data.iter().map(|candidate| candidate.id).collect();
            }
            if ui.button("Clear selection").clicked() {
                state.selected.clear();
            }
            for (label, buyer) in [
                ("Approve for importers", true),
                ("Approve for exporters", false),
            ] {
                if ui
                    .add_enabled(!state.selected.is_empty(), egui::Button::new(label))
                    .clicked()
                {
                    let eligible = data
                        .iter()
                        .filter(|candidate| state.selected.contains(&candidate.id))
                        .filter_map(|candidate| {
                            let (company, _) = (if buyer {
                                &candidate.buyer
                            } else {
                                &candidate.seller
                            })
                            .as_ref()?;
                            detail_contacts::eligible(&self.db, candidate, *company)
                                .ok()
                                .filter(|eligible| *eligible)?;
                            Some((candidate.id, Some(*company)))
                        })
                        .collect();
                    state.bulk = Some((eligible, state.selected.len()));
                }
            }
            if ui
                .add_enabled(
                    !state.selected.is_empty() && state.status.unwrap_or("pending") == "pending",
                    egui::Button::new("Reject selected"),
                )
                .clicked()
            {
                state.bulk = Some((
                    state.selected.iter().map(|id| (*id, None)).collect(),
                    state.selected.len(),
                ));
            }
            if ui
                .add_enabled(state.after > 0, egui::Button::new("First page"))
                .clicked()
            {
                state.after = 0;
                refresh = true;
            }
            if ui
                .add_enabled(data.len() == 100, egui::Button::new("Next page"))
                .clicked()
            {
                if let Some(last) = data.last() {
                    state.after = last.id;
                    refresh = true;
                }
            }
        });
        if let Some((entries, total)) = &state.bulk {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "{total} selected · {} eligible · {} skipped",
                    entries.len(),
                    total - entries.len()
                ));
                if ui
                    .add_enabled(!entries.is_empty(), egui::Button::new("Confirm review"))
                    .clicked()
                {
                    decisions.extend(entries.iter().copied());
                    refresh = true;
                }
                if ui.button("Cancel").clicked() {
                    refresh = true;
                }
            });
            if refresh {
                state.bulk = None;
            }
        }
        if data.is_empty() {
            ui.label("No contacts on this page.");
        }
        egui::ScrollArea::both().show(ui, |ui| {
            egui::Grid::new("detail_candidate_grid")
                .striped(true)
                .show(ui, |ui| {
                    for title in [
                        "",
                        "Shipment",
                        "Type",
                        "Value found in Detail",
                        "Ownership evidence",
                        "Review",
                    ] {
                        ui.strong(title);
                    }
                    ui.end_row();
                    for candidate in data {
                        ui.push_id(candidate.id, |ui| {
                            let selected = state.selected.contains(&candidate.id);
                            let mut checked = selected;
                            if ui
                                .add_enabled(
                                    candidate.status == "pending",
                                    egui::Checkbox::without_text(&mut checked),
                                )
                                .changed()
                            {
                                if checked {
                                    state.selected.insert(candidate.id);
                                } else {
                                    state.selected.remove(&candidate.id);
                                }
                            }
                            if ui.link(crate::db::record_code(candidate.record)).clicked() {
                                record = Some(candidate.record);
                            }
                            ui.label(&candidate.kind);
                            if ui.link(&candidate.value).clicked() {
                                state.expanded = if state.expanded == Some(candidate.id) {
                                    None
                                } else {
                                    Some(candidate.id)
                                };
                                state.edit_value.clone_from(&candidate.value);
                                state.owner = None;
                                state.person = 0;
                                state.new_person.clear();
                                state.company_search.clear();
                                state.company_matches.clear();
                            }
                            ui.label(
                                candidate
                                    .suggested()
                                    .map_or("Needs check", |(reason, _)| reason),
                            );
                            ui.horizontal(|ui| {
                                if candidate.status == "pending" {
                                    for (label, side) in [
                                        ("Approve importer", &candidate.buyer),
                                        ("Approve exporter", &candidate.seller),
                                    ] {
                                        if let Some((id, name)) = side {
                                            if ui.button(label).on_hover_text(name).clicked() {
                                                decisions.push((candidate.id, Some(*id)));
                                            }
                                        }
                                    }
                                    if ui.button("Reject").clicked() {
                                        decisions.push((candidate.id, None));
                                    }
                                } else {
                                    ui.label(&candidate.status);
                                    if candidate.status == "rejected"
                                        && ui.small_button("Undo rejection").clicked()
                                    {
                                        undo = Some(candidate.id);
                                    }
                                }
                            });
                            ui.end_row();
                        });
                    }
                });
        });
        if let Some(candidate) = data
            .iter()
            .find(|candidate| Some(candidate.id) == state.expanded)
        {
            ui.separator();
            ui.label(format!(
                "{} · {} · HS {} · {}",
                crate::db::record_code(candidate.record),
                candidate.date,
                candidate.hs,
                candidate.product
            ));
            for (label, company, country) in [
                ("Importer", &candidate.buyer, &candidate.buyer_country),
                ("Exporter", &candidate.seller, &candidate.seller_country),
            ] {
                if let Some((id, name)) = company {
                    ui.label(format!("{label} {name} · {country}"));
                    if let Ok(values) = crate::contacts::all(&self.db.conn, *id) {
                        for value in values
                            .iter()
                            .filter(|value| value.status == "approved")
                            .take(8)
                        {
                            ui.label(format!("{} {}", value.kind, value.value));
                        }
                    }
                }
            }
            ui.label("Original shipment Detail");
            if let Some((before, after)) = candidate.detail.split_once(&candidate.value) {
                let mut layout = egui::text::LayoutJob::default();
                let normal = egui::TextFormat {
                    color: ui.visuals().text_color(),
                    ..Default::default()
                };
                layout.append(before, 0., normal.clone());
                layout.append(
                    &candidate.value,
                    0.,
                    egui::TextFormat {
                        background: ui.visuals().selection.bg_fill,
                        ..normal.clone()
                    },
                );
                layout.append(after, 0., normal);
                ui.label(layout);
            } else {
                ui.label(&candidate.detail);
            }
            if candidate.status == "pending" {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Value to approve");
                    ui.text_edit_singleline(&mut state.edit_value);
                    for (label, company) in [
                        ("Choose importer", &candidate.buyer),
                        ("Choose exporter", &candidate.seller),
                    ] {
                        if let Some(owner) = company {
                            if ui.button(label).clicked() {
                                state.owner = Some(owner.clone());
                                state.person = 0;
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.company_search)
                            .hint_text("Find another company"),
                    );
                    if ui
                        .add_enabled(
                            !state.company_search.trim().is_empty(),
                            egui::Button::new("Search"),
                        )
                        .clicked()
                    {
                        state.company_matches = self
                            .db
                            .list_companies(state.company_search.trim(), false, 8, 0)
                            .unwrap_or_default()
                            .into_iter()
                            .map(|company| (company.id, company.name))
                            .collect();
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for owner in &state.company_matches {
                        if ui.button(&owner.1).clicked() {
                            state.owner = Some(owner.clone());
                            state.person = 0;
                        }
                    }
                });
                if let Some((company, name)) = &state.owner {
                    ui.label(format!("Assign to {name}"));
                    if matches!(candidate.kind.as_str(), "email" | "phone") {
                        if let Ok(mut statement) = self
                            .db
                            .conn
                            .prepare("SELECT id,name FROM people WHERE company_id=? ORDER BY name")
                        {
                            if let Ok(people) = statement.query_map([company], |row| {
                                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                            }) {
                                ui.horizontal_wrapped(|ui| {
                                    ui.selectable_value(&mut state.person, 0, "Company contact");
                                    for person in people.flatten() {
                                        ui.selectable_value(&mut state.person, person.0, person.1);
                                    }
                                });
                            }
                        }
                        if state.person == 0 {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.new_person)
                                    .hint_text("New person name, optional"),
                            );
                        }
                    }
                    if ui.button("Approve edited contact").clicked() {
                        let assignment = detail_contacts::Assignment {
                            company: *company,
                            value: &state.edit_value,
                            person: state.person,
                            new_person: if state.person == 0 {
                                &state.new_person
                            } else {
                                ""
                            },
                        };
                        match detail_contacts::assign(&self.db, candidate.id, assignment) {
                            Ok(true) => {
                                state.notice = Some("Contact approved.".into());
                                refresh = true;
                            }
                            Ok(false) => {
                                state.notice =
                                    Some("Candidate already reviewed. Refresh the list.".into());
                            }
                            Err(error) => {
                                state.notice = Some(error.to_string());
                            }
                        }
                    }
                }
            }
        }
        if let Some(id) = undo {
            match detail_contacts::undo_rejection(&self.db, id) {
                Ok(true) => {
                    state.notice = Some("Rejection undone.".into());
                    refresh = true;
                }
                _ => {
                    state.notice = Some("Could not undo the rejection.".into());
                }
            }
        }
        if !decisions.is_empty() {
            let mut saved = 0;
            let mut failed = 0;
            for (candidate, company) in decisions {
                match detail_contacts::review(&self.db, candidate, company) {
                    Ok(true) => saved += 1,
                    _ => failed += 1,
                }
            }
            state.notice = Some(format!("{saved} reviewed, {failed} require another check"));
            logging::event("contacts", "detail_review", failed == 0, Some(saved), None);
            refresh = true;
        }
        if refresh {
            state.candidates = None;
        }
        if let Some(id) = record {
            self.open_record(id);
        }
    }
}

#[derive(Default)]
pub struct Activity {
    events: Option<Vec<logging::Event>>,
    search: String,
    module: String,
    from: String,
    to: String,
    session: String,
    batch: String,
    job: String,
    outcome: u8,
    confirm_clear: bool,
    notice: String,
}

impl App {
    pub fn show_activity(&mut self, ui: &mut Ui) {
        let state = &mut self.activity;
        let mut export = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Refresh").clicked() {
                state.events = None;
            }
            if ui.button("Export CSV").clicked() {
                export = Some("csv");
            }
            if ui.button("Export JSON").clicked() {
                export = Some("json");
            }
            if ui.button("Open log folder").clicked() {
                let program = if cfg!(windows) {
                    "explorer"
                } else if cfg!(target_os = "macos") {
                    "open"
                } else {
                    "xdg-open"
                };
                let _ = std::process::Command::new(program)
                    .arg(crate::settings::data_dir())
                    .spawn();
            }
            if ui.button("Clear rotated logs").clicked() {
                state.confirm_clear = true;
            }
        });
        if state.confirm_clear {
            ui.horizontal(|ui| {
                ui.label("Delete the rotated activity log?");
                if ui.button("Delete").clicked() {
                    state.notice = match logging::clear_old_activity() {
                        Ok(()) => "Rotated activity log removed.",
                        Err(_) => "Could not remove the rotated activity log.",
                    }
                    .into();
                    state.events = None;
                    state.confirm_clear = false;
                }
                if ui.button("Cancel").clicked() {
                    state.confirm_clear = false;
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            for (field, hint) in [
                (&mut state.search, "Action or error code"),
                (&mut state.module, "Module"),
                (&mut state.from, "From YYYY-MM-DD"),
                (&mut state.to, "To YYYY-MM-DD"),
                (&mut state.session, "Session"),
                (&mut state.batch, "Batch ID"),
                (&mut state.job, "Job ID"),
            ] {
                ui.add(
                    egui::TextEdit::singleline(field)
                        .hint_text(hint)
                        .desired_width(130.),
                );
            }
            for (value, label) in [(0, "All"), (1, "Success"), (2, "Failure")] {
                ui.selectable_value(&mut state.outcome, value, label);
            }
        });
        let search = state.search.trim().to_ascii_lowercase();
        let filtered = state
            .events
            .get_or_insert_with(logging::activity)
            .iter()
            .filter(|event| {
                let date = event.time.get(..10).unwrap_or("");
                (state.from.is_empty() || date >= state.from.as_str())
                    && (state.to.is_empty() || date <= state.to.as_str())
                    && event.module.contains(state.module.trim())
                    && event.session.contains(state.session.trim())
                    && event
                        .batch
                        .as_deref()
                        .unwrap_or("")
                        .contains(state.batch.trim())
                    && (state.job.trim().is_empty()
                        || state
                            .job
                            .trim()
                            .parse::<i64>()
                            .ok()
                            .is_some_and(|id| event.job == Some(id)))
                    && (state.outcome == 0 || (state.outcome == 1) == event.success)
                    && (event.action.contains(&search)
                        || event
                            .code
                            .as_deref()
                            .unwrap_or("")
                            .to_ascii_lowercase()
                            .contains(&search))
            })
            .collect::<Vec<_>>();
        let succeeded = filtered.iter().filter(|event| event.success).count();
        ui.label(format!(
            "{} events · {succeeded} successful · {} failed",
            filtered.len(),
            filtered.len() - succeeded
        ));
        if let Some(extension) = export {
            if let Some(path) = rfd::FileDialog::new()
                .set_file_name(format!("trade-activity.{extension}"))
                .save_file()
            {
                let result = (|| -> anyhow::Result<()> {
                    if extension == "csv" {
                        let mut csv = csv::Writer::from_path(path)?;
                        for event in &filtered {
                            csv.serialize(*event)?;
                        }
                        csv.flush()?;
                    } else {
                        std::fs::write(path, serde_json::to_vec_pretty(&filtered)?)?;
                    }
                    Ok(())
                })();
                state.notice = if result.is_ok() {
                    "Activity exported."
                } else {
                    "Could not export the activity log."
                }
                .into();
            }
        }
        if !state.notice.is_empty() {
            ui.label(&state.notice);
        }
        egui::ScrollArea::vertical().show_rows(ui, 28., filtered.len(), |ui, range| {
            for event in &filtered[range] {
                ui.horizontal(|ui| {
                    ui.label(&event.time);
                    ui.label(format!("{} · {}", event.module, event.action));
                    if let Some(count) = event.count {
                        ui.label(count.to_string());
                    }
                    if let Some(duration) = event.duration_ms {
                        ui.label(format!("{duration} ms"));
                    }
                    if let Some(code) = &event.code {
                        ui.label(code);
                    }
                    if ui.small_button("Copy").clicked() {
                        if let Ok(text) = serde_json::to_string_pretty(event) {
                            ui.ctx().copy_text(text);
                        }
                    }
                });
            }
        });
    }
}
