//! Opportunities: importers ranked for prospecting, with the price panel above (V3).
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::{Opp, PricePanel, Product};
use eframe::egui::{self, RichText};

#[derive(Default)]
pub struct OppsState {
    pub list: Option<(Vec<Opp>, PricePanel)>,
    pub job: Option<Job<(Vec<Opp>, PricePanel)>>,
    pub err: Option<String>,
    pub loaded: bool,
    pub dirty: bool,
    pub product: i64,
    pub products: Vec<Product>,
}

impl App {
    pub fn show_opps(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.opps.job, &mut self.opps.list, &mut self.opps.err);
        if (!self.opps.loaded || self.opps.dirty) && self.opps.job.is_none() {
            self.opps.loaded = true;
            self.opps.dirty = false;
            self.opps.products = self.db.list_products().unwrap_or_default();
            let pid = self.opps.product;
            self.opps.job = Some(jobs::spawn(&self.ctx, move |db| Ok((db.opportunities(200, pid)?, db.price_panel("", "", pid)?))));
        }
        heading(ui, "Opportunities");
        muted(ui, "Importers ranked for prospecting. The score (0-100) is a sorting aid, not a chance of winning the buyer.");
        ui.horizontal(|ui| {
            let cur = self.opps.products.iter().find(|p| p.id == self.opps.product).map(|p| p.name.clone()).unwrap_or_else(|| "All products".into());
            egui::ComboBox::from_id_salt("opp_prod").selected_text(cur).show_ui(ui, |ui| {
                if ui.selectable_label(self.opps.product == 0, "All products").clicked() { self.opps.product = 0; self.opps.dirty = true; }
                for p in self.opps.products.clone() {
                    if ui.selectable_label(self.opps.product == p.id, &p.name).clicked() { self.opps.product = p.id; self.opps.dirty = true; }
                }
            });
            if self.opps.job.is_some() { ui.spinner(); }
        });
        if let Some(e) = &self.opps.err { ui.colored_label(WARN, e); }
        let mut open = None;
        let mut add = None;
        if let Some((list, p)) = &self.opps.list {
            ui.add_space(6.0);
            card(ui, "Price per kg across all visible shipments", |ui| {
                if p.n == 0 {
                    muted(ui, "No price yet. On Clean up, press 'Normalise units' then 'Fill price per kg'.");
                } else {
                    ui.horizontal_wrapped(|ui| {
                        tile(ui, "Median", &price(p.median));
                        tile(ui, "25th - 75th %", &format!("{} - {}", price(p.p25), price(p.p75)));
                        tile(ui, "Min - Max", &format!("{} - {}", price(p.min), price(p.max)));
                        tile(ui, "Shipments priced", &int(p.n));
                        tile(ui, "Confidence", p.confidence());
                    });
                    muted(ui, "Observed customs unit values, not supplier quotations. Samples and flagged outliers are left out.");
                }
            });
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt("opps_scroll").show(ui, |ui| {
                for o in list {
                    card(ui, "", |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}", o.score)).size(22.0).color(ACCENT));
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    if ui.link(RichText::new(&o.name).strong()).clicked() { open = Some(o.id); }
                                    if icon_button(ui, egui_phosphor::regular::PLUS_CIRCLE, "Add to CRM", "Creates a lead with status New prospect and starts its timeline.", true).clicked() { add = Some(o.id); }
                                });
                                ui.label(RichText::new(format!(
                                    "{}  |  {} shipments  |  {} suppliers  |  {}  |  last {}",
                                    o.country, int(o.shipments), o.suppliers, if o.kg > 0.0 { weight(o.kg) } else { money(o.value) }, o.last
                                )).color(MUTED).size(13.0));
                                ui.label(RichText::new(&o.reason).size(13.0));
                            });
                        });
                    });
                    ui.add_space(4.0);
                }
            });
        }
        if let Some(id) = open { self.open_company(id); }
        if let Some(id) = add { self.crm_do(super::crm::Act::Add(id)); }
    }
}
