use super::widgets::*;
use super::App;
use crate::db::Db;
use crate::settings::{data_dir, db_path, Settings};
use eframe::egui;

#[derive(Default)]
pub struct SettingsState {
    pub keywords_text: String,
    pub keywords_loaded: bool,
    ai_probe: Option<super::jobs::Job<String>>,
    ai_result: Option<String>,
    ai_error: Option<String>,
}

impl App {
    pub fn show_settings(&mut self, ui: &mut egui::Ui) {
        if !self.set.keywords_loaded {
            self.set.keywords_loaded = true;
            self.set.keywords_text = self.settings.keywords.join(", ");
        }
        heading(ui, "Settings");
        ui.add_space(6.0);
        let mut save = false;
        let mut reapply = false;
        let mut backup = false;
        let mut restore = false;
        egui::ScrollArea::vertical().id_salt("settings_scroll").show(ui, |ui| {
            card(ui, "Appearance", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Interface size");
                    save |= ui.add(egui::DragValue::new(&mut self.settings.zoom).range(0.8..=1.8).speed(0.01).fixed_decimals(2)).changed();
                    muted(ui, "1.00 = normal, 1.10 = default. Make it larger if text or buttons feel small.");
                });
            });
            ui.add_space(8.0);
            card(ui, "Sample / low-value rules", |ui| {
                muted(ui, "Samples are kept in the database but left out of totals and charts unless you tick 'Include samples'.");
                muted(ui, "A weight or amount only counts when the database really reported it (blank or 0 never makes a sample).");
                egui::Grid::new("rules_grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Amount below ($)");
                    save |= ui.add(egui::DragValue::new(&mut self.settings.amount_threshold).range(0.0..=100000.0).speed(1.0)).changed();
                    ui.end_row();
                    ui.label("Small shipment: weight below (kg)");
                    save |= ui.add(egui::DragValue::new(&mut self.settings.weight_threshold).range(0.0..=100000.0).speed(0.5)).changed();
                    ui.end_row();
                    ui.label("Text clues");
                    if ui.add(egui::TextEdit::singleline(&mut self.set.keywords_text).hint_text("SAMPLE, DHL, COURIER, FEDEX").desired_width(320.0)).changed() {
                        self.settings.keywords = self.set.keywords_text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                        save = true;
                    }
                    ui.end_row();
                });
                if ui.button("Apply these rules to all saved records").clicked() {
                    reapply = true;
                }
            });
            ui.add_space(8.0);
            card(ui, "Collecting", |ui| {
                egui::Grid::new("collect_settings").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Pause between pages (s)");
                    ui.horizontal(|ui| {
                        save |= ui.add(egui::DragValue::new(&mut self.settings.min_delay_s).range(0.5..=60.0).speed(0.1)).changed();
                        ui.label("to");
                        save |= ui.add(egui::DragValue::new(&mut self.settings.max_delay_s).range(0.5..=120.0).speed(0.1)).changed();
                    });
                    ui.end_row();
                    ui.label("Max pages per search (0 = all)");
                    save |= ui.add(egui::DragValue::new(&mut self.settings.max_pages).range(0..=10000)).changed();
                    ui.end_row();
                    ui.label("Website search page");
                    save |= ui.add(egui::TextEdit::singleline(&mut self.settings.base_url).desired_width(420.0)).changed();
                    ui.end_row();
                    ui.label("Chrome/Chromium path");
                    save |= ui
                        .add(egui::TextEdit::singleline(&mut self.settings.chromium_path).hint_text("empty = the app downloads its own Chromium").desired_width(420.0))
                        .changed();
                    ui.end_row();
                });
                muted(ui, "If the website changes its form, put an edited copy of fill.js in the data folder; it replaces the built-in one.");
            });
            ui.add_space(8.0);
            card(ui,"AI Enrichment",|ui|{
                save |= ui.checkbox(&mut self.settings.ai.enabled,"Enable AI enrichment").changed();
                ui.label("Provider: Codex CLI with ChatGPT sign-in");
                for (label,path,extension) in [
                    ("Codex CLI",&mut self.settings.ai.codex,"exe"),
                    ("Obscura",&mut self.settings.ai.obscura,"exe"),
                    ("Trade Agent",&mut self.settings.ai.agent,"exe"),
                    ("Enrichment guide",&mut self.settings.ai.instructions,"md"),
                ] {
                    ui.horizontal(|ui|{
                        ui.label(label);
                        save |= ui.add(egui::TextEdit::singleline(path).hint_text("Automatic").desired_width(300.)).changed();
                        if ui.button("Browse…").clicked(){
                            if let Some(file)=rfd::FileDialog::new().add_filter(label,&[extension]).pick_file(){
                                *path=file.to_string_lossy().into_owned();
                                save=true;
                            }
                        }
                    });
                }
                ui.horizontal_wrapped(|ui|{
                    save |= ui.add(egui::DragValue::new(&mut self.settings.ai.company_timeout).range(15..=900).prefix("Company timeout ").suffix(" s")).changed();
                    save |= ui.add(egui::DragValue::new(&mut self.settings.ai.batch_timeout).range(60..=7200).prefix("Batch timeout ").suffix(" s")).changed();
                    save |= ui.add(egui::DragValue::new(&mut self.settings.ai.retries).range(0..=2).prefix("Temporary AI retries ")).changed();
                    if ui.add_enabled(self.set.ai_probe.is_none(),egui::Button::new("Test connection")).clicked(){
                        let config=self.settings.ai.clone();
                        self.set.ai_result=None;
                        self.set.ai_error=None;
                        self.set.ai_probe=Some(super::jobs::spawn(&self.ctx,move |_|crate::ai::test_connection(&config)));
                    }
                });
                if super::jobs::poll(&mut self.set.ai_probe,&mut self.set.ai_result,&mut self.set.ai_error){ui.spinner();}
                if let Some(result)=&self.set.ai_result{ui.label(result);}
                if let Some(error)=&self.set.ai_error{ui.colored_label(egui::Color32::DARK_RED,error);}
            });
            ui.add_space(8.0);
            card(ui, "Backup and restore", |ui| {
                muted(ui, &format!("Database: {}", db_path().display()));
                ui.horizontal(|ui| {
                    if ui.button("Back up now...").clicked() {
                        backup = true;
                    }
                    if ui.button("Restore from backup...").clicked() {
                        restore = true;
                    }
                    if ui.button("Open data folder").clicked() {
                        let dir = data_dir();
                        let _ = if cfg!(windows) {
                            std::process::Command::new("explorer").arg(dir).spawn()
                        } else if cfg!(target_os = "macos") {
                            std::process::Command::new("open").arg(dir).spawn()
                        } else {
                            std::process::Command::new("xdg-open").arg(dir).spawn()
                        };
                    }
                });
                muted(ui, "Restoring replaces the current database with the backup file.");
            });
        });

        if save {
            crate::logging::event("settings","changed",true,None,None);
            if self.settings.max_delay_s < self.settings.min_delay_s {
                self.settings.max_delay_s = self.settings.min_delay_s;
            }
            self.settings.save();
        }
        if reapply {
            let s: Settings = self.settings.clone();
            match self.db.reapply_sample_rules(&s) {
                Ok(n) => {
                    self.toast(format!("Rules applied: {} records changed", int(n as i64)));
                    self.data_changed();
                }
                Err(e) => self.toast(format!("Failed: {e}")),
            }
        }
        if backup {
            let name = format!("trade_data_backup_{}.sqlite", chrono::Local::now().format("%Y%m%d_%H%M"));
            if let Some(path) = rfd::FileDialog::new().set_file_name(&name).save_file() {
                match self.db.backup_to(&path) {
                    Ok(_) => self.toast("Backup saved"),
                    Err(e) => self.toast(format!("Backup failed: {e}")),
                }
            }
        }
        if restore && (self.pair.enabled() || self.collect.running() || self.desk.ai_running()) {
            self.toast("Disconnect sync and stop collection and enrichment before restoring a backup.");
            return;
        }
        if restore {
            if let Some(path) = rfd::FileDialog::new().add_filter("SQLite", &["sqlite", "db"]).pick_file() {
                match self.restore_from(&path) {
                    Ok(_) => {
                        self.toast("Backup restored");
                        self.data_changed();
                    }
                    Err(e) => self.toast(format!("Restore failed: {e}")),
                }
            }
        }
    }

    fn restore_from(&mut self, path: &std::path::Path) -> anyhow::Result<()> {
        anyhow::ensure!(path.canonicalize()? != db_path().canonicalize()?, "Choose a backup, not the open database");
        let pre=data_dir().join(format!("backup_before_restore_{}.sqlite",chrono::Local::now().format("%Y%m%d_%H%M%S_%f")));
        self.db.backup_to(&pre)?;
        // Validate and migrate only a staging copy. Keep the source backup unchanged.
        let stage=data_dir().join(format!("restore-{}.stage",std::process::id()));
        let source=rusqlite::Connection::open_with_flags(path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        anyhow::ensure!(source.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0))?=="ok","Backup failed integrity check");
        source.prepare("SELECT raw_json FROM records LIMIT 1")?;
        if stage.exists(){std::fs::remove_file(&stage)?;}
        source.execute("VACUUM INTO ?1",[stage.to_string_lossy().as_ref()])?;
        drop(source);
        {
            let test = Db::open(&stage)?;
            test.overview()?;
        }
        let src=rusqlite::Connection::open(&stage)?;
        {
            let backup=rusqlite::backup::Backup::new(&src,&mut self.db.conn)?;
            backup.run_to_completion(128,std::time::Duration::from_millis(20),None)?;
        }
        drop(src);
        let _=std::fs::remove_file(stage);
        self.crm=Default::default();
        self.collect.searches_dirty=true;
        Ok(())
    }
}
