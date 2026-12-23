use super::theme::*;
use crate::db::{record_code, RecordRow};
use eframe::egui::{self, pos2, vec2, Align2, FontId, Rect, RichText, Sense, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Line, Plot, PlotPoints};

pub fn int(v: i64) -> String {
    let s = v.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if v < 0 {
        out.push('-');
    }
    out.chars().rev().collect()
}

pub fn money(v: f64) -> String {
    let a = v.abs();
    if a >= 1e9 {
        format!("${:.2}B", v / 1e9)
    } else if a >= 1e6 {
        format!("${:.2}M", v / 1e6)
    } else if a >= 1e4 {
        format!("${:.1}K", v / 1e3)
    } else {
        format!("${}", int(v.round() as i64))
    }
}

pub fn weight(kg: f64) -> String {
    if kg >= 1e6 {
        format!("{:.2} kt", kg / 1e6)
    } else if kg >= 1e3 {
        format!("{:.1} t", kg / 1e3)
    } else {
        format!("{:.1} kg", kg)
    }
}

pub fn price(v: f64) -> String {
    if v >= 100.0 {
        format!("${:.0}", v)
    } else {
        format!("${:.2}", v)
    }
}

pub fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(RichText::new(title).strong().color(MUTED));
                ui.add_space(4.0);
            }
            add(ui)
        })
        .inner
}

pub fn tile(ui: &mut egui::Ui, label: &str, value: &str) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_min_width(120.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(label).color(MUTED).size(12.0));
                ui.label(RichText::new(value).size(if value.chars().count() > 12 { 15.0 } else { 22.0 }).strong());
            });
        });
}

pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(26.0).strong());
}

pub fn muted(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED));
}

#[derive(Clone, Copy)]
pub enum Fmt {
    Money,
    Weight,
    Count,
    Price,
}

fn fmt(f: Fmt, v: f64) -> String {
    match f {
        Fmt::Money => money(v),
        Fmt::Weight => weight(v),
        Fmt::Count => int(v as i64),
        Fmt::Price => price(v),
    }
}

/// A ranked list with proportional bars. Returns the index that was clicked.
pub fn bar_list(ui: &mut egui::Ui, items: &[(String, f64)], f: Fmt) -> Option<usize> {
    if items.is_empty() {
        muted(ui, "No data");
        return None;
    }
    let max = items.iter().map(|x| x.1).fold(0.0_f64, f64::max).max(1e-9);
    let mut clicked = None;
    for (i, (label, v)) in items.iter().enumerate() {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 22.0), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
        let label_w = (w * 0.45).clamp(90.0, 280.0);
        let val_w = 84.0;
        let bar_x = rect.left() + label_w + 8.0;
        let bar_w = (w - label_w - val_w - 16.0).max(10.0);
        let frac = ((*v / max) as f32).clamp(0.0, 1.0);
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(rect, 4.0, Color32Ext::faint());
        }
        p.with_clip_rect(Rect::from_min_size(rect.min, vec2(label_w, 22.0))).text(
            pos2(rect.left() + 2.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            TEXT,
        );
        p.rect_filled(
            Rect::from_min_size(pos2(bar_x, rect.top() + 5.0), vec2((bar_w * frac).max(2.0), 12.0)),
            3.0,
            ACCENT_SOFT,
        );
        p.text(
            pos2(rect.right() - 2.0, rect.center().y),
            Align2::RIGHT_CENTER,
            fmt(f, *v),
            FontId::proportional(13.0),
            MUTED,
        );
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

struct Color32Ext;
impl Color32Ext {
    fn faint() -> egui::Color32 {
        egui::Color32::from_rgb(242, 245, 248)
    }
}

/// A simple line chart over labelled x positions.
pub fn line_chart(ui: &mut egui::Ui, id: &str, points: &[(String, f64)], f: Fmt, height: f32) {
    if points.len() < 2 {
        muted(ui, if points.is_empty() { "No data" } else { "Not enough points for a trend (need 2+ months)" });
        if let Some((l, v)) = points.first() {
            ui.label(format!("{l}: {}", fmt(f, *v)));
        }
        return;
    }
    let labels: Vec<String> = points.iter().map(|p| p.0.clone()).collect();
    let pts: PlotPoints = points.iter().enumerate().map(|(i, p)| [i as f64, p.1]).collect();
    let labels_x = labels.clone();
    let labels_hover = labels.clone();
    Plot::new(id.to_string())
        .height(height)
        .allow_scroll(false)
        .allow_zoom(false)
        .allow_drag(false)
        .allow_boxed_zoom(false)
        .show_grid([false, true])
        .x_axis_formatter(move |m, _| {
            let i = m.value.round();
            if (m.value - i).abs() < 0.01 && i >= 0.0 && (i as usize) < labels_x.len() {
                labels_x[i as usize].clone()
            } else {
                String::new()
            }
        })
        .y_axis_formatter(move |m, _| fmt(f, m.value))
        .label_formatter(move |_, p| {
            let i = p.x.round();
            let l = if i >= 0.0 && (i as usize) < labels_hover.len() { labels_hover[i as usize].clone() } else { String::new() };
            format!("{l}\n{}", fmt(f, p.y))
        })
        .show(ui, |plot_ui| {
            plot_ui.line(Line::new(pts).color(ACCENT).width(2.0_f32));
        });
}

pub struct SortSpec<'a> {
    pub col: &'a mut String,
    pub desc: &'a mut bool,
}

/// Table of records. Returns (clicked record id, sort changed).
pub fn records_table(
    ui: &mut egui::Ui,
    salt: &str,
    rows: &[RecordRow],
    selected: Option<i64>,
    mut sort: Option<SortSpec>,
    height: f32,
) -> (Option<i64>, bool) {
    let mut clicked = None;
    let mut sort_changed = false;
    egui::ScrollArea::horizontal().id_salt(format!("{salt}_h")).show(ui, |ui| {
        TableBuilder::new(ui)
            .id_salt(salt)
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .max_scroll_height(height)
            .column(Column::exact(24.0))
            .column(Column::initial(80.0))
            .column(Column::initial(84.0))
            .column(Column::initial(56.0))
            .column(Column::initial(76.0))
            .column(Column::initial(190.0).clip(true))
            .column(Column::initial(190.0).clip(true))
            .column(Column::initial(260.0).clip(true))
            .column(Column::initial(64.0))
            .column(Column::initial(84.0))
            .column(Column::initial(84.0))
            .column(Column::initial(76.0))
            .column(Column::initial(170.0).clip(true))
            .column(Column::initial(70.0))
            .column(Column::initial(120.0).clip(true))
            .header(24.0, |mut h| {
                for label in [
                    "", "ID", "Date", "Type", "HS Code", "Exporter", "Importer", "Detail", "Qty", "Weight", "Amount",
                    "Unit price", "Route", "Quality", "Flags",
                ] {
                    h.col(|ui| {
                        let sortable = crate::db::SORT_COLS.iter().any(|(n, _)| *n == label);
                        if let (true, Some(s)) = (sortable, sort.as_mut()) {
                            let arrow = if s.col.as_str() == label { if *s.desc { " v" } else { " ^" } } else { "" };
                            if ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).strong()).sense(Sense::click())).clicked() {
                                if s.col.as_str() == label {
                                    *s.desc = !*s.desc;
                                } else {
                                    *s.col = label.to_string();
                                    *s.desc = false;
                                }
                                sort_changed = true;
                            }
                        } else {
                            ui.label(RichText::new(label).strong());
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, rows.len(), |mut row| {
                    let r = &rows[row.index()];
                    row.set_selected(selected == Some(r.id));
                    row.col(|ui| {
                        if r.starred {
                            ui.label(RichText::new("*").color(WARN).strong());
                        }
                    });
                    row.col(|ui| {
                        ui.label(record_code(r.id));
                    });
                    row.col(|ui| {
                        ui.label(&r.trade_date);
                    });
                    row.col(|ui| {
                        ui.label(&r.trade_type);
                    });
                    row.col(|ui| {
                        ui.label(&r.hs_code);
                    });
                    row.col(|ui| {
                        ui.label(&r.exporter);
                    });
                    row.col(|ui| {
                        ui.label(&r.importer);
                    });
                    row.col(|ui| {
                        ui.label(&r.detail);
                    });
                    row.col(|ui| {
                        ui.label(if r.qty > 0.0 { format!("{}", r.qty) } else { "0".into() });
                    });
                    row.col(|ui| {
                        ui.label(if r.gross_weight > 0.0 { format!("{:.1}", r.gross_weight) } else { "0".into() });
                    });
                    row.col(|ui| {
                        ui.label(if r.amount > 0.0 { format!("{:.2}", r.amount) } else { "0".into() });
                    });
                    row.col(|ui| {
                        ui.label(if r.unit_price > 0.0 { price(r.unit_price) } else { "-".into() });
                    });
                    row.col(|ui| {
                        ui.label(format!("{} > {}", r.exporter_country, r.importer_country));
                    });
                    row.col(|ui| {
                        let c = match r.completeness.as_str() {
                            "Full" => GOOD,
                            "Partial" => WARN,
                            _ => MUTED,
                        };
                        ui.label(RichText::new(&r.completeness).color(c));
                    });
                    row.col(|ui| {
                        if r.is_sample {
                            ui.label(RichText::new("Sample").color(WARN)).on_hover_text(&r.sample_reason);
                        }
                    });
                    if row.response().clicked() {
                        clicked = Some(r.id);
                    }
                });
            });
    });
    (clicked, sort_changed)
}

/// The one prominent button of a screen: lifts, gains a shadow and darkens on hover.
pub fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(15.5), egui::Color32::WHITE);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(40.0, 22.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() && enabled, 0.15);
    if ui.is_rect_visible(rect) {
        let r = rect.translate(vec2(0.0, -2.0 * t));
        let hot = egui::Color32::from_rgb(40, 84, 114);
        let fill = if enabled { ACCENT.lerp_to_gamma(hot, t) } else { egui::Color32::from_rgb(190, 198, 206) };
        if enabled {
            ui.painter().rect_filled(r.translate(vec2(0.0, 3.0 + 2.0 * t)).expand(t), 9.0, egui::Color32::from_black_alpha((16.0 + 34.0 * t) as u8));
        }
        ui.painter().rect_filled(r, 9.0, fill);
        ui.painter().galley(r.center() - galley.size() / 2.0, galley, egui::Color32::WHITE);
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Left-nav row with an icon.
pub fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, label));
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 8.0, ACCENT_SOFT);
        p.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 8.0), vec2(3.0, 22.0)), 2.0, ACCENT);
    } else if t > 0.0 {
        p.rect_filled(rect, 8.0, egui::Color32::from_rgb(240, 243, 246).gamma_multiply(t));
    }
    let col = if selected { ACCENT } else { TEXT };
    p.text(pos2(rect.left() + 18.0, rect.center().y), Align2::LEFT_CENTER, icon, FontId::proportional(18.0), col);
    p.text(pos2(rect.left() + 46.0, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(15.0), col);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A foldable group: the answer to "keep the screen calm, hide what is rarely needed".
pub fn accordion<R>(ui: &mut egui::Ui, title: &str, open: bool, add: impl FnOnce(&mut egui::Ui) -> R) {
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::CollapsingHeader::new(RichText::new(title).strong().size(15.0)).default_open(open).show(ui, |ui| {
            ui.add_space(4.0);
            add(ui);
            ui.add_space(4.0);
        });
    });
}

/// Subtle icon-only button; hovering shows a clear label and a one-line description.
pub fn icon_button(ui: &mut egui::Ui, icon: &str, label: &str, desc: &str, enabled: bool) -> egui::Response {
    let b = egui::Button::new(egui::RichText::new(icon).size(22.0))
        .min_size(egui::vec2(46.0, 46.0))
        .frame(true);
    let r = ui.add_enabled(enabled, b);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled && ui.is_enabled(), label));
    r.on_hover_ui(|ui| {
        ui.set_max_width(260.0);
        ui.label(egui::RichText::new(label).strong());
        ui.label(egui::RichText::new(desc).weak());
    })
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}
