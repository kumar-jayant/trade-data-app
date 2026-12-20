//! Shared analysis (totals, rankings, trends, prices) plus the Product, Country and Compare pages.

use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::*;
use anyhow::Result;
use eframe::egui::{self, RichText};

#[derive(Default, Clone)]
pub struct Analysis {
    pub totals: Totals,
    pub top_exp: Vec<(String, f64)>,
    pub top_imp: Vec<(String, f64)>,
    pub top_exp_cty: Vec<(String, f64)>,
    pub top_imp_cty: Vec<(String, f64)>,
    pub top_hs: Vec<(String, f64)>,
    pub top_prod: Vec<(String, f64)>,
    pub monthly: Vec<(String, f64, i64, f64)>,
    pub flow: Vec<(String, String, f64, i64)>,
    pub price_month: Vec<PricePoint>,
    pub price_imp_cty: Vec<PricePoint>,
    pub price_exp_cty: Vec<PricePoint>,
    pub price_exp: Vec<PricePoint>,
    pub price_imp: Vec<PricePoint>,
    pub outliers: Vec<Outlier>,
    pub recent: Vec<RecordRow>,
    pub per_kg: bool,
    /// No values reported: rankings use weight instead of value.
    pub by_weight: bool,
}

pub fn compute(db: &Db, f: &Filter, per_kg: bool) -> Result<Analysis> {
    let totals = db.totals(f)?;
    let by_weight = totals.amount <= 0.0 && totals.weight > 0.0;
    let metric = if by_weight { Metric::Weight } else { Metric::Amount };
    Ok(Analysis {
        by_weight,
        totals,
        top_exp: db.top(f, Dim::Exporter, metric, 10)?,
        top_imp: db.top(f, Dim::Importer, metric, 10)?,
        top_exp_cty: db.top(f, Dim::ExporterCountry, metric, 10)?,
        top_imp_cty: db.top(f, Dim::ImporterCountry, metric, 10)?,
        top_hs: db.top(f, Dim::Hs, metric, 10)?,
        top_prod: db.top(f, Dim::Product, metric, 10)?,
        monthly: db.monthly(f)?,
        flow: db.country_flow(f, 12)?,
        price_month: db.price_by(f, PriceGroup::Month, per_kg, 60)?,
        price_imp_cty: db.price_by(f, PriceGroup::ImporterCountry, per_kg, 10)?,
        price_exp_cty: db.price_by(f, PriceGroup::ExporterCountry, per_kg, 10)?,
        price_exp: db.price_by(f, PriceGroup::Exporter, per_kg, 10)?,
        price_imp: db.price_by(f, PriceGroup::Importer, per_kg, 10)?,
        outliers: db.price_outliers(f, per_kg, 25)?,
        recent: db.query_records(f, "Date", true, 100, 0)?,
        per_kg,
    })
}

/// Company profile: partners are the *other* side of the company's own shipments.
pub fn compute_company(db: &Db, id: i64, include_samples: bool, per_kg: bool) -> Result<Analysis> {
    let f = Filter { company_id: Some(id), include_samples, ..Default::default() };
    let mut a = compute(db, &f, per_kg)?;
    let as_importer = Filter { importer_co: Some(id), include_samples, ..Default::default() };
    let as_exporter = Filter { exporter_co: Some(id), include_samples, ..Default::default() };
    let metric = if a.by_weight { Metric::Weight } else { Metric::Amount };
    a.top_exp = db.top(&as_importer, Dim::Exporter, metric, 10)?; // suppliers
    a.top_imp = db.top(&as_exporter, Dim::Importer, metric, 10)?; // customers
    Ok(a)
}

fn pp(v: &[PricePoint]) -> Vec<(String, f64)> {
    v.iter().map(|p| (format!("{} ({})", p.label, p.n), p.price)).collect()
}

pub struct ShowLabels {
    pub exp: &'static str,
    pub imp: &'static str,
}

/// Renders an analysis. Returns a record id if the user clicked one.
pub fn show(ui: &mut egui::Ui, a: &Analysis, salt: &str, compact: bool, labels: ShowLabels) -> Option<i64> {
    let mut open = None;
    let mf = if a.by_weight { Fmt::Weight } else { Fmt::Money };
    let t = &a.totals;
    ui.horizontal_wrapped(|ui| {
        tile(ui, "Shipments", &int(t.records));
        tile(ui, "Total value", &money(t.amount));
        tile(ui, "Total weight", &weight(t.weight));
        tile(ui, "First - last date", &if t.first.is_empty() { "-".into() } else { format!("{} - {}", t.first, t.last) });
        tile(ui, "No weight / no value", &format!("{} / {}", int(t.no_weight), int(t.no_amount)));
    });
    ui.add_space(8.0);

    ui.columns(2, |c| {
        card(&mut c[0], labels.exp, |ui| {
            bar_list(ui, &a.top_exp, mf);
        });
        card(&mut c[1], labels.imp, |ui| {
            bar_list(ui, &a.top_imp, mf);
        });
    });
    ui.add_space(8.0);
    ui.columns(2, |c| {
        card(&mut c[0], "Exporter countries", |ui| {
            bar_list(ui, &a.top_exp_cty, mf);
        });
        card(&mut c[1], "Importer countries", |ui| {
            bar_list(ui, &a.top_imp_cty, mf);
        });
    });
    ui.add_space(8.0);
    ui.columns(2, |c| {
        card(&mut c[0], "HS codes", |ui| {
            bar_list(ui, &a.top_hs, mf);
        });
        card(&mut c[1], "Products (individual listings, by description)", |ui| {
            bar_list(ui, &a.top_prod, mf);
        });
    });
    ui.add_space(8.0);
    card(ui, if a.by_weight { "Monthly weight (no values reported)" } else { "Monthly value" }, |ui| {
        let pts: Vec<(String, f64)> = a.monthly.iter().map(|m| (m.0.clone(), if a.by_weight { m.3 } else { m.1 })).collect();
        line_chart(ui, &format!("{salt}_monthly"), &pts, mf, 170.0);
    });
    if compact {
        return None;
    }
    ui.add_space(8.0);
    card(ui, "Country to country flow", |ui| {
        let items: Vec<(String, f64)> =
            a.flow.iter().map(|f| (format!("{}  >  {}  ({} shipments)", f.0, f.1, int(f.3)), f.2)).collect();
        bar_list(ui, &items, mf);
    });

    let unit = if a.per_kg { "per kg" } else { "per unit (qty)" };
    ui.add_space(8.0);
    card(ui, &format!("Price trend, {unit} (weighted average, records with real values only)"), |ui| {
        let pts: Vec<(String, f64)> = a.price_month.iter().map(|p| (p.label.clone(), p.price)).collect();
        line_chart(ui, &format!("{salt}_price"), &pts, Fmt::Price, 170.0);
    });
    ui.add_space(8.0);
    ui.columns(2, |c| {
        card(&mut c[0], &format!("Price by importer country, {unit}"), |ui| {
            bar_list(ui, &pp(&a.price_imp_cty), Fmt::Price);
        });
        card(&mut c[1], &format!("Price by exporter country, {unit}"), |ui| {
            bar_list(ui, &pp(&a.price_exp_cty), Fmt::Price);
        });
    });
    ui.add_space(8.0);
    ui.columns(2, |c| {
        card(&mut c[0], &format!("Price by importer, {unit}"), |ui| {
            bar_list(ui, &pp(&a.price_imp), Fmt::Price);
        });
        card(&mut c[1], &format!("Price by exporter, {unit}"), |ui| {
            bar_list(ui, &pp(&a.price_exp), Fmt::Price);
        });
    });
    ui.add_space(8.0);
    card(ui, "Unusual prices (far from the typical price of this selection)", |ui| {
        if a.outliers.is_empty() {
            muted(ui, "None found (needs at least 8 records with a price).");
        }
        for o in &a.outliers {
            ui.horizontal(|ui| {
                if ui.link(record_code(o.id)).clicked() {
                    open = Some(o.id);
                }
                ui.label(format!(
                    "{}  |  typical {}  |  {:.1}x {}",
                    price(o.price),
                    price(o.typical),
                    if o.ratio >= 1.0 { o.ratio } else { 1.0 / o.ratio },
                    if o.ratio >= 1.0 { "higher" } else { "lower" }
                ));
            });
        }
    });
    ui.add_space(8.0);
    card(ui, "Latest shipments (individual listings)", |ui| {
        let (c, _) = records_table(ui, &format!("{salt}_recent"), &a.recent, None, None, 320.0);
        if c.is_some() {
            open = c;
        }
    });
    open
}

// ------------------------------------------------------------------ Product page

pub struct ProductState {
    pub filter: Filter,
    pub per_kg: bool,
    pub data: Option<Analysis>,
    pub job: Option<Job<Analysis>>,
    pub err: Option<String>,
}

impl Default for ProductState {
    fn default() -> Self {
        ProductState { filter: Filter::default(), per_kg: false, data: None, job: None, err: None }
    }
}

fn date_trade_row(ui: &mut egui::Ui, f: &mut Filter) {
    ui.label("From");
    ui.add(egui::TextEdit::singleline(&mut f.date_from).hint_text("YYYY-MM-DD").desired_width(90.0));
    ui.label("To");
    ui.add(egui::TextEdit::singleline(&mut f.date_to).hint_text("YYYY-MM-DD").desired_width(90.0));
    egui::ComboBox::from_id_salt("trade_type_cb")
        .selected_text(if f.trade_type.is_empty() { "Import + Export".to_string() } else { f.trade_type.clone() })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut f.trade_type, String::new(), "Import + Export");
            ui.selectable_value(&mut f.trade_type, "Import".into(), "Import");
            ui.selectable_value(&mut f.trade_type, "Export".into(), "Export");
        });
}

impl App {
    pub fn show_product(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.product.job, &mut self.product.data, &mut self.product.err);
        heading(ui, "Product");
        muted(ui, "Everything about one product: who trades it, where, and at what price. Each shipment stays its own listing.");
        ui.add_space(6.0);
        let mut run = self.product.data.is_none()
            && self.product.job.is_none()
            && !self.product.filter.hs.is_empty()
            && std::env::var_os("TDA_PRODUCT_HS").is_some();
        card(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("HS code (starts with)");
                ui.add(egui::TextEdit::singleline(&mut self.product.filter.hs).desired_width(90.0));
                ui.label("Product words");
                let r = ui.add(egui::TextEdit::singleline(&mut self.product.filter.product).hint_text("e.g. basmati rice").desired_width(200.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    run = true;
                }
                date_trade_row(ui, &mut self.product.filter);
                ui.checkbox(&mut self.product.per_kg, "Price per kg");
                if ui.button("Analyse").clicked() {
                    run = true;
                }
            });
        });
        if run {
            let mut f = self.product.filter.clone();
            f.include_samples = self.settings.include_samples;
            let per_kg = self.product.per_kg;
            self.product.job = Some(jobs::spawn(&self.ctx, move |db| compute(db, &f, per_kg)));
        }
        ui.add_space(6.0);
        if self.product.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Analysing...");
            });
        }
        if let Some(e) = &self.product.err {
            ui.colored_label(WARN, e);
        }
        let mut open = None;
        if let Some(a) = &self.product.data {
            egui::ScrollArea::vertical().id_salt("product_scroll").show(ui, |ui| {
                open = show(ui, a, "product", false, ShowLabels { exp: "Top exporters", imp: "Top importers" });
            });
        } else if self.product.job.is_none() {
            muted(ui, "Enter an HS code and/or product words, then press Analyse.");
        }
        if let Some(id) = open {
            self.open_record(id);
        }
    }

    // ------------------------------------------------------------------ Country page

    pub fn show_country(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.country.job, &mut self.country.data, &mut self.country.err);
        heading(ui, "Country");
        muted(ui, "What a country imports or exports, with whom, and at what price.");
        ui.add_space(6.0);
        let mut run = false;
        card(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Country");
                let r = ui.add(egui::TextEdit::singleline(&mut self.country.country).hint_text("e.g. India").desired_width(160.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    run = true;
                }
                egui::ComboBox::from_id_salt("country_mode")
                    .selected_text(["As importer (buying)", "As exporter (selling)", "Either side"][self.country.mode])
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.country.mode, 0, "As importer (buying)");
                        ui.selectable_value(&mut self.country.mode, 1, "As exporter (selling)");
                        ui.selectable_value(&mut self.country.mode, 2, "Either side");
                    });
                date_trade_row(ui, &mut self.country.filter);
                ui.checkbox(&mut self.country.per_kg, "Price per kg");
                if ui.button("Analyse").clicked() {
                    run = true;
                }
            });
        });
        if run && !self.country.country.trim().is_empty() {
            let mut f = self.country.filter.clone();
            f.include_samples = self.settings.include_samples;
            let c = self.country.country.trim().to_string();
            match self.country.mode {
                0 => f.importer_country = c,
                1 => f.exporter_country = c,
                _ => f.country = c,
            }
            let per_kg = self.country.per_kg;
            self.country.job = Some(jobs::spawn(&self.ctx, move |db| compute(db, &f, per_kg)));
        }
        ui.add_space(6.0);
        if self.country.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Analysing...");
            });
        }
        if let Some(e) = &self.country.err {
            ui.colored_label(WARN, e);
        }
        let mut open = None;
        if let Some(a) = &self.country.data {
            egui::ScrollArea::vertical().id_salt("country_scroll").show(ui, |ui| {
                open = show(ui, a, "country", false, ShowLabels { exp: "Top exporters", imp: "Top importers" });
            });
        } else if self.country.job.is_none() {
            muted(ui, "Type a country name (as written in your data, e.g. 'India' or 'IN') and press Analyse.");
        }
        if let Some(id) = open {
            self.open_record(id);
        }
    }

    // ------------------------------------------------------------------ Compare page

    pub fn show_compare(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.compare.job_a, &mut self.compare.data_a, &mut self.compare.err);
        jobs::poll(&mut self.compare.job_b, &mut self.compare.data_b, &mut self.compare.err);
        heading(ui, "Compare two companies");
        muted(ui, "Side by side: totals, products, partners and countries.");
        ui.add_space(6.0);
        let mut pick: Option<(usize, i64, String)> = None;
        card(ui, "", |ui| {
            ui.columns(2, |c| {
                for (side, ui) in c.iter_mut().enumerate() {
                    let (q, sel, res) = if side == 0 {
                        (&mut self.compare.qa, &self.compare.a, &mut self.compare.ra)
                    } else {
                        (&mut self.compare.qb, &self.compare.b, &mut self.compare.rb)
                    };
                    ui.label(RichText::new(if side == 0 { "Company A" } else { "Company B" }).strong());
                    if let Some((_, n)) = sel {
                        ui.label(RichText::new(n.as_str()).color(ACCENT));
                    }
                    let r = ui.add(egui::TextEdit::singleline(q).hint_text("search by name").desired_width(f32::INFINITY));
                    if r.changed() {
                        *res = self.db.list_companies(q, false, 6, 0).unwrap_or_default();
                    }
                    for co in res.iter() {
                        if ui.button(format!("{}  ({} shipments)", co.name, int(co.shipments))).clicked() {
                            pick = Some((side, co.id, co.name.clone()));
                        }
                    }
                }
            });
            ui.checkbox(&mut self.compare.per_kg, "Price per kg");
        });
        if let Some((side, id, name)) = pick {
            let inc = self.settings.include_samples;
            let per_kg = self.compare.per_kg;
            let job = jobs::spawn(&self.ctx, move |db| compute_company(db, id, inc, per_kg));
            if side == 0 {
                self.compare.a = Some((id, name));
                self.compare.job_a = Some(job);
                self.compare.data_a = None;
                self.compare.ra.clear();
                self.compare.qa.clear();
            } else {
                self.compare.b = Some((id, name));
                self.compare.job_b = Some(job);
                self.compare.data_b = None;
                self.compare.rb.clear();
                self.compare.qb.clear();
            }
        }
        if let Some(e) = &self.compare.err {
            ui.colored_label(WARN, e);
        }
        ui.add_space(6.0);
        egui::ScrollArea::vertical().id_salt("compare_scroll").show(ui, |ui| {
            ui.columns(2, |c| {
                for (side, ui) in c.iter_mut().enumerate() {
                    let (data, job, sel) = if side == 0 {
                        (&self.compare.data_a, &self.compare.job_a, &self.compare.a)
                    } else {
                        (&self.compare.data_b, &self.compare.job_b, &self.compare.b)
                    };
                    if let Some((_, n)) = sel {
                        ui.label(RichText::new(n.as_str()).size(16.0).strong());
                    }
                    if job.is_some() {
                        ui.spinner();
                    }
                    if let Some(a) = data {
                        show(
                            ui,
                            a,
                            if side == 0 { "cmp_a" } else { "cmp_b" },
                            true,
                            ShowLabels { exp: "Suppliers (exporters selling to it)", imp: "Customers (importers buying from it)" },
                        );
                    }
                }
            });
        });
    }
}

pub struct CountryState {
    pub country: String,
    pub mode: usize,
    pub filter: Filter,
    pub per_kg: bool,
    pub data: Option<Analysis>,
    pub job: Option<Job<Analysis>>,
    pub err: Option<String>,
}

impl Default for CountryState {
    fn default() -> Self {
        CountryState { country: String::new(), mode: 0, filter: Filter::default(), per_kg: false, data: None, job: None, err: None }
    }
}

#[derive(Default)]
pub struct CompareState {
    pub qa: String,
    pub qb: String,
    pub ra: Vec<CompanyRow>,
    pub rb: Vec<CompanyRow>,
    pub a: Option<(i64, String)>,
    pub b: Option<(i64, String)>,
    pub data_a: Option<Analysis>,
    pub data_b: Option<Analysis>,
    pub job_a: Option<Job<Analysis>>,
    pub job_b: Option<Job<Analysis>>,
    pub per_kg: bool,
    pub err: Option<String>,
}
