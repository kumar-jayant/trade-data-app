pub mod analysis;
mod collect;
mod console;
mod companies;
mod dashboard;
pub mod jobs;
mod offline;
mod settings_view;
mod tools;
mod opps;
mod enrichment;
mod crm;
mod pair;
mod report;
mod review;
pub mod theme;
pub mod widgets;

use crate::db::{record_code, Db, Filter};
use crate::settings::{db_path, Settings};
use eframe::egui::{self, RichText};
use std::time::{Duration, Instant};
use theme::*;
use widgets::*;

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
    Cleanup,
    Leads,
    Opps,
    Enrich,
    Console,
    DetailReview,
    Activity,
    Crm,
    Pair,
    Report,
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
    pub tools: tools::ToolsState,
    pub desk: enrichment::Desk,
    pub console: console::State,
    pub command_service: crate::commands::Service,
    control_window_attached: bool,
    pub detail_review: review::DetailReview,
    pub activity: review::Activity,
    pub opps: opps::OppsState,
    pub crm: crm::CrmState,
    pub pair: pair::Pair,
    pub report: report::ReportState,
    pub palette_open: bool,
    pub palette_q: String,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        cc.egui_ctx.set_fonts(fonts);
        let db = Db::open(&db_path()).expect("could not open the database");
        let _ = db.conn.execute("UPDATE searches SET status='interrupted' WHERE status='running'", []);
        let _ = db.conn.execute("UPDATE agent_requests SET decision='interrupted' WHERE decision='applying'", []);
        let backup_error=db.daily_backup(&crate::settings::data_dir()).err();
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
            "cleanup" => Page::Cleanup,
            "leads" => Page::Leads,
            "enrich" => Page::Enrich,
            "console" => Page::Console,
            "opps" => Page::Opps,
            "crm" => Page::Crm,
            "report" => Page::Report,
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
        let command_service=crate::commands::Service::new(db_path(),settings.ai.clone());
        App {
            ctx: cc.egui_ctx.clone(),
            db,
            settings,
            page,
            toast: backup_error.map(|e|(format!("Daily backup failed: {e}"),Instant::now())),
            dash: Default::default(),
            collect: collect::CollectState::new(),
            offline: offline::OfflineState::new(),
            companies,
            merges: Default::default(),
            product,
            country: Default::default(),
            compare: Default::default(),
            set: Default::default(),
            tools: Default::default(),
            desk: Default::default(),
            console: Default::default(),
            command_service,
            control_window_attached: false,
            detail_review: Default::default(),
            activity: Default::default(),
            opps: Default::default(),
            crm: Default::default(),
            pair: Default::default(),
            report: Default::default(),
            palette_open: false,
            palette_q: String::new(),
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
        self.opps.dirty = true;
        self.companies.list_dirty = true;
        self.companies.detail_dirty = true;
        self.merges.dirty = true;
        self.offline.dirty = true;
    }
}

enum Pal {
    Go(Page),
    Record(i64),
    Company(i64, String),
    Search(String),
}

const NAV: &[(&str, &[(Page, &str, &str)])] = &[
    ("COLLECT", &[(Page::Collect, regular::CLOUD_ARROW_DOWN, "Collect data")]),
    (
        "EXPLORE",
        &[
            (Page::Dashboard, regular::HOUSE, "Dashboard"),
            (Page::Offline, regular::MAGNIFYING_GLASS, "Offline search"),
            (Page::Enrich, regular::MAGNIFYING_GLASS, "Enrichment"),
            (Page::DetailReview, regular::ADDRESS_BOOK, "Review Detail contacts"),
            (Page::Opps, regular::TARGET, "Opportunities"),
            (Page::Crm, regular::HANDSHAKE, "CRM"),
            (Page::Pair, regular::DEVICE_MOBILE, "Companion"),
            (Page::Product, regular::PACKAGE, "Product"),
            (Page::Country, regular::GLOBE, "Country"),
        ],
    ),
    (
        "COMPANIES",
        &[
            (Page::Companies, regular::BUILDINGS, "Profiles"),
            (Page::Merges, regular::GIT_MERGE, "Merge"),
            (Page::Compare, regular::SCALES, "Compare"),
            (Page::Leads, regular::ADDRESS_BOOK, "Leads"),
        ],
    ),
    ("DATA & SYSTEM", &[(Page::Cleanup, regular::BROOM, "Clean up"), (Page::Activity, regular::FILE_ARROW_UP, "Activity Logs"),
        (Page::Console, regular::GEAR, "Command Console"),
        (Page::Report, regular::FILE_ARROW_UP, "Report"), (Page::Settings, regular::GEAR, "Settings")]),
];

use egui_phosphor::regular;

fn page_title(p: Page) -> &'static str {
    NAV.iter().flat_map(|g| g.1.iter()).find(|i| i.0 == p).map(|i| i.2).unwrap_or("")
}

impl App {
    fn palette(&mut self, ctx: &egui::Context) {
        let q = self.palette_q.trim().to_string();
        let mut items: Vec<(String, Pal)> = vec![];
        for (_, g) in NAV {
            for (p, icon, label) in g.iter() {
                if q.is_empty() || label.to_lowercase().contains(&q.to_lowercase()) {
                    items.push((format!("{icon}  Go to {label}"), Pal::Go(*p)));
                }
            }
        }
        if !q.is_empty() {
            if let Some(id) = crate::db::parse_record_code(&q).filter(|_| q.to_uppercase().starts_with("TR-")) {
                items.insert(0, (format!("{}  Open record {}", regular::HASH, record_code(id)), Pal::Record(id)));
            }
            for c in self.db.list_companies(&q, false, 5, 0).unwrap_or_default() {
                items.push((format!("{}  Company: {}", regular::BUILDINGS, c.name), Pal::Company(c.id, c.name)));
            }
            items.push((format!("{}  Search saved data for \"{}\"", regular::MAGNIFYING_GLASS, q), Pal::Search(q.clone())));
        }
        let mut chosen: Option<usize> = None;
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Window::new("palette")
            .title_bar(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 90.0])
            .fixed_size([580.0, 0.0])
            .frame(egui::Frame::popup(&ctx.style()).corner_radius(14).inner_margin(14).shadow(egui::epaint::Shadow { offset: [0, 10], blur: 30, spread: 2, color: egui::Color32::from_black_alpha(50) }))
            .show(ctx, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.palette_q).hint_text("Type a page, company, product word or TR-ID...").desired_width(f32::INFINITY).font(egui::FontId::proportional(18.0)));
                r.request_focus();
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !items.is_empty() {
                    chosen = Some(0);
                }
                ui.add_space(8.0);
                egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                    for (i, (label, _)) in items.iter().enumerate() {
                        let resp = ui.add_sized([ui.available_width(), 34.0], egui::SelectableLabel::new(i == 0, label.as_str()));
                        if resp.clicked() {
                            chosen = Some(i);
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Enter to open the first result   Esc to close").size(12.0).color(MUTED));
            });
        if let Some(i) = chosen {
            match items.swap_remove(i).1 {
                Pal::Go(p) => self.page = p,
                Pal::Record(id) => self.open_record(id),
                Pal::Company(id, _) => self.open_company(id),
                Pal::Search(t) => self.open_filter(Filter { text: t, include_samples: self.settings.include_samples, ..Default::default() }),
            }
            close = true;
        }
        if close {
            self.palette_open = false;
            self.palette_q.clear();
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if !self.control_window_attached {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle)=frame.window_handle() {
                if let RawWindowHandle::Win32(window)=handle.as_raw(){
                    self.command_service.attach_window(window.hwnd.get());
                    self.control_window_attached=true;
                }
            }
        }
        self.poll_command_approvals(ctx);
        ctx.set_zoom_factor(self.settings.zoom.clamp(0.8, 1.8));
        self.poll_collect();
        self.poll_pair();
        self.desk_windows(ctx);
        let k = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
        if ctx.input_mut(|i| i.consume_shortcut(&k)) {
            self.palette_open = !self.palette_open;
            self.palette_q.clear();
        }

        egui::SidePanel::left("nav")
            .exact_width(216.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0_f32, BORDER)).inner_margin(egui::Margin::symmetric(12, 16)))
            .show(ctx, |ui| {
                ui.label(RichText::new("Trade Data").size(20.0).strong().color(ACCENT));
                ui.label(RichText::new("collect, clean, explore").size(12.0).color(MUTED));
                ui.add_space(14.0);
                egui::ScrollArea::vertical().id_salt("nav_scroll").show(ui, |ui| {
                    for (group, items) in NAV {
                        ui.add_space(10.0);
                        ui.label(RichText::new(*group).size(11.5).strong().color(MUTED));
                        ui.add_space(2.0);
                        for (p, icon, label) in items.iter() {
                            if nav_item(ui, icon, label, self.page == *p).clicked() {
                                if self.page!=*p {crate::logging::event("navigation","screen_changed",true,None,None);}
                                self.page = *p;
                            }
                        }
                    }
                    ui.add_space(18.0);
                    if ui
                        .checkbox(&mut self.settings.include_samples, "Count samples in totals")
                        .on_hover_text("Samples are always kept; this only decides whether charts and totals count them.")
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
            });

        egui::TopBottomPanel::top("topbar")
            .exact_height(54.0)
            .frame(egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0_f32, BORDER)).inner_margin(egui::Margin::symmetric(18, 8)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(page_title(self.page)).size(17.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hint = if cfg!(target_os = "macos") { "Cmd K" } else { "Ctrl K" };
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(270.0, 34.0), egui::Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Search or jump to"));
                        let t = ctx.animate_bool_with_time(resp.id, resp.hovered(), 0.12);
                        let p = ui.painter();
                        p.rect_filled(rect, 9.0, egui::Color32::from_rgb(243, 245, 248).lerp_to_gamma(ACCENT_SOFT, t * 0.6));
                        p.rect_stroke(rect, 9.0, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
                        p.text(rect.left_center() + egui::vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, format!("{}  Search or jump to...", regular::MAGNIFYING_GLASS), egui::FontId::proportional(14.0), MUTED);
                        let kb = egui::Rect::from_center_size(rect.right_center() - egui::vec2(34.0, 0.0), egui::vec2(52.0, 22.0));
                        p.rect_filled(kb, 6.0, PANEL);
                        p.rect_stroke(kb, 6.0, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
                        p.text(kb.center(), egui::Align2::CENTER_CENTER, hint, egui::FontId::proportional(12.0), MUTED);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.palette_open = true;
                            self.palette_q.clear();
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(24, 20)))
            .show(ctx, |ui| match self.page {
                Page::Dashboard => self.show_dashboard(ui),
                Page::Collect => self.show_collect(ui),
                Page::Offline => self.show_offline(ui),
                Page::Companies => self.show_companies(ui),
                Page::Merges => self.show_merges(ui),
                Page::Product => self.show_product(ui),
                Page::Country => self.show_country(ui),
                Page::Compare => self.show_compare(ui),
                Page::Cleanup => self.show_cleanup(ui),
                Page::Leads => self.show_leads(ui),
                Page::Enrich => self.show_enrichment(ui),
                Page::Console => self.show_console(ui),
                Page::DetailReview => self.show_detail_review(ui),
                Page::Activity => self.show_activity(ui),
                Page::Opps => self.show_opps(ui),
                Page::Crm => self.show_crm(ui),
                Page::Pair => self.show_pair(ui),
                Page::Report => self.show_report(ui),
                Page::Settings => self.show_settings(ui),
            });

        if self.palette_open {
            self.palette(ctx);
        }

        if let Some((msg, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(5) {
                egui::Area::new("toast".into()).anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -16.0]).show(ctx, |ui| {
                    egui::Frame::new().fill(TEXT).corner_radius(8).inner_margin(12).show(ui, |ui| {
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
