pub mod analysis;
mod collect;
mod companies;
mod dashboard;
pub mod jobs;
mod offline;
mod settings_view;
pub mod theme;
pub mod widgets;

use crate::db::{record_code, Db, Filter};
use crate::settings::{db_path, Settings};
use eframe::egui::{self, RichText};
use std::time::{Duration, Instant};
use theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Dashboard,
    Collect,
    Offline,
    Companies,
    Merges,
    Product,
    Country,
    Compare,
    Settings,
}

pub struct App {
    pub ctx: egui::Context,
    pub db: Db,
    pub settings: Settings,
    pub page: Page,
    pub toast: Option<(String, Instant)>,
    pub dash: dashboard::DashState,
    pub collect: collect::CollectState,
    pub offline: offline::OfflineState,
    pub companies: companies::CompaniesState,
    pub merges: companies::MergesState,
    pub product: analysis::ProductState,
    pub country: analysis::CountryState,
    pub compare: analysis::CompareState,
    pub set: settings_view::SettingsState,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let db = Db::open(&db_path()).expect("could not open the database");
        let settings = Settings::load();
        // developer shortcut for screenshots / tests: TDA_PAGE=offline|companies|merges|product|country|compare|collect|settings
        let page = match std::env::var("TDA_PAGE").unwrap_or_default().as_str() {
            "collect" => Page::Collect,
            "offline" => Page::Offline,
            "companies" => Page::Companies,
            "merges" => Page::Merges,
            "product" => Page::Product,
            "country" => Page::Country,
            "compare" => Page::Compare,
            "settings" => Page::Settings,
            _ => Page::Dashboard,
        };
        let mut companies: companies::CompaniesState = Default::default();
        if let Some(id) = std::env::var("TDA_SELECT_COMPANY").ok().and_then(|v| v.parse().ok()) {
            companies.selected = Some(id);
            companies.detail_dirty = true;
        }
        let mut product: analysis::ProductState = Default::default();
        if let Ok(hs) = std::env::var("TDA_PRODUCT_HS") {
            product.filter.hs = hs;
        }
        App {
            ctx: cc.egui_ctx.clone(),
            db,
            settings,
            page,
            toast: None,
            dash: Default::default(),
            collect: collect::CollectState::new(),
            offline: offline::OfflineState::new(),
            companies,
            merges: Default::default(),
            product,
            country: Default::default(),
            compare: Default::default(),
            set: Default::default(),
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    /// Opens one record (by ID) in the offline search.
    pub fn open_record(&mut self, id: i64) {
        self.offline.filter = Filter { text: record_code(id), include_samples: true, ..Default::default() };
        self.offline.page = 0;
        self.offline.selected_id = Some(id);
        self.offline.dirty = true;
        self.page = Page::Offline;
    }

    pub fn open_company(&mut self, id: i64) {
        self.companies.selected = Some(id);
        self.companies.detail_dirty = true;
        self.page = Page::Companies;
    }

    pub fn open_filter(&mut self, f: Filter) {
        self.offline.filter = f;
        self.offline.page = 0;
        self.offline.dirty = true;
        self.page = Page::Offline;
    }

    /// Call after data changed (new rows, merges, sample rules ...).
    pub fn data_changed(&mut self) {
        self.dash.dirty = true;
        self.companies.list_dirty = true;
        self.companies.detail_dirty = true;
        self.merges.dirty = true;
        self.offline.dirty = true;
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_collect();

        egui::SidePanel::left("nav")
            .exact_width(190.0)
            .frame(egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0_f32, BORDER)).inner_margin(12))
            .show(ctx, |ui| {
                ui.label(RichText::new("Trade Data").size(18.0).strong().color(ACCENT));
                ui.label(RichText::new("collect, clean, explore").size(11.0).color(MUTED));
                ui.add_space(14.0);
                let items = [
                    (Page::Dashboard, "Dashboard"),
                    (Page::Collect, "Collect data"),
                    (Page::Offline, "Offline search"),
                    (Page::Companies, "Companies"),
                    (Page::Merges, "Merge companies"),
                    (Page::Product, "Product"),
                    (Page::Country, "Country"),
                    (Page::Compare, "Compare"),
                    (Page::Settings, "Settings"),
                ];
                for (p, label) in items {
                    let mut text = RichText::new(label);
                    if self.page == p {
                        text = text.strong().color(ACCENT);
                    }
                    if ui.add_sized([ui.available_width(), 28.0], egui::SelectableLabel::new(self.page == p, text)).clicked() {
                        self.page = p;
                    }
                }
                ui.add_space(16.0);
                ui.separator();
                ui.add_space(6.0);
                if ui
                    .checkbox(&mut self.settings.include_samples, "Include samples in totals and charts")
                    .on_hover_text("Sample / low-value records are always kept; this only decides whether charts and totals count them.")
                    .changed()
                {
                    self.settings.save();
                    self.data_changed();
                }
                if self.collect.running() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Collecting...").color(ACCENT));
                    });
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(16))
            .show(ctx, |ui| match self.page {
                Page::Dashboard => self.show_dashboard(ui),
                Page::Collect => self.show_collect(ui),
                Page::Offline => self.show_offline(ui),
                Page::Companies => self.show_companies(ui),
                Page::Merges => self.show_merges(ui),
                Page::Product => self.show_product(ui),
                Page::Country => self.show_country(ui),
                Page::Compare => self.show_compare(ui),
                Page::Settings => self.show_settings(ui),
            });

        if let Some((msg, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(5) {
                egui::Area::new("toast".into())
                    .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -16.0])
                    .show(ctx, |ui| {
                        egui::Frame::new()
                            .fill(TEXT)
                            .corner_radius(8)
                            .inner_margin(12)
                            .show(ui, |ui| {
                                ui.label(RichText::new(msg).color(egui::Color32::WHITE));
                            });
                    });
                ctx.request_repaint_after(Duration::from_millis(500));
            } else {
                self.toast = None;
            }
        }
    }
}
