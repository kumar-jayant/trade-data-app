//! Opportunities: importers ranked for prospecting, with the price panel above (V3).
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::{Opp, PricePanel, Product};
use eframe::egui::{self, RichText};

#[derive(Default)]
pub struct OppsState {
    pub chosen: std::collections::BTreeSet<i64>,
    pub markets: Vec<(String,usize,f64)>,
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
            self.opps.markets = if pid>0 {self.db.country_prices(pid).unwrap_or_default()} else {vec![]};
            self.opps.job = Some(jobs::spawn(&self.ctx, move |db| {
                let leads=db.crm_data(None)?.leads.into_iter().map(|l|l.id).collect::<std::collections::HashSet<_>>();
                Ok((db.opportunities(usize::MAX,pid)?.into_iter().filter(|o|!leads.contains(&o.id)).take(200).collect(),db.price_panel("","",pid)?))
            }));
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
        if !self.opps.markets.is_empty() {
            ui.collapsing("Median USD/kg by destination for this product",|ui|{
                egui::ScrollArea::vertical().id_salt("markets").max_height(130.0).show(ui,|ui|{
                    for (country,n,median) in &self.opps.markets { ui.label(format!("{country}   {} / kg   ({n} prices)",price(*median))); }
                });
            });
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.opps.chosen.is_empty(),egui::Button::new(format!("Add {} selected to CRM",self.opps.chosen.len()))).clicked() {
                match self.db.add_selected(&self.opps.chosen.iter().copied().collect::<Vec<_>>()) {
                    Ok(()) => { self.opps.chosen.clear(); self.opps.dirty=true; self.crm.dirty=true; self.toast("Selected buyers added"); },
                    Err(e) => self.opps.err=Some(e.to_string())
                }
            }
            if ui.button("Export Opportunities").on_hover_text("Selected buyers or all opportunities if none selected").clicked(){
                let ids=self.opps.chosen.iter().copied().collect::<Vec<_>>();
                self.export_directory(false,&ids);
            }
            if ui.button("Clear selection").clicked() { self.opps.chosen.clear(); }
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
                            let mut chosen=self.opps.chosen.contains(&o.id);
                            if ui.checkbox(&mut chosen,"").changed() {
                                if chosen { self.opps.chosen.insert(o.id); } else { self.opps.chosen.remove(&o.id); }
                            }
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

impl App {
    pub(super) fn export_directory(&mut self,leads:bool,ids:&[i64]){
        let name=if leads{"Leads"}else{"Opportunities"};
        let Some(path)=rfd::FileDialog::new().add_filter("Excel",&["xlsx"]).add_filter("CSV",&["csv"])
            .set_file_name(format!("{name}.xlsx")).save_file() else{return};
        match crate::export::directory(&self.db,leads,ids,&path){
            Ok(n)=>self.toast(&format!("Exported {n} rows")),
            Err(e)=>self.toast(&e.to_string()),
        }
    }
}
