use crate::db::{record_code, Db, Filter, RecordRow};
use anyhow::{anyhow, Result};
use rust_xlsxwriter::{Format, Workbook};
use std::path::Path;

const HEADERS: &[&str] = &[
    "ID", "Date", "Type", "HS Code", "Exporter", "Importer", "Detail", "Qty", "Gross Weight", "Net Weight",
    "Amount($)", "Unit Price($)", "Exporter Country", "Importer Country", "Local Port", "Foreign Port",
    "Transaction Mode", "Database", "Completeness", "Sample", "Sample reason", "Starred", "Tags", "Note",
];

fn text_cells(r: &RecordRow) -> Vec<String> {
    vec![
        record_code(r.id),
        r.trade_date.clone(),
        r.trade_type.clone(),
        r.hs_code.clone(),
        r.exporter.clone(),
        r.importer.clone(),
        r.detail.clone(),
    ]
}

fn text_cells_tail(r: &RecordRow) -> Vec<String> {
    vec![
        r.exporter_country.clone(),
        r.importer_country.clone(),
        r.local_port.clone(),
        r.foreign_port.clone(),
        r.transaction_mode.clone(),
        r.db_name.clone(),
        r.completeness.clone(),
        if r.is_sample { "Yes".into() } else { "No".into() },
        r.sample_reason.clone(),
        if r.starred { "Yes".into() } else { "No".into() },
        r.tags.clone(),
        r.note.clone(),
    ]
}

fn num(v: f64) -> String {
    if v == 0.0 {
        "0".into()
    } else {
        format!("{v}")
    }
}

pub fn export_csv(db: &Db, f: &Filter, path: &Path) -> Result<usize> {
    let mut w = csv::Writer::from_path(path)?;
    w.write_record(HEADERS)?;
    let mut n = 0;
    db.for_each_record(f, |r| {
        let mut row = text_cells(r);
        row.extend([num(r.qty), num(r.gross_weight), num(r.net_weight), num(r.amount), num(r.unit_price)]);
        row.extend(text_cells_tail(r));
        w.write_record(&row)?;
        n += 1;
        Ok(())
    })?;
    w.flush()?;
    Ok(n)
}

pub fn export_xlsx(db: &Db, f: &Filter, path: &Path) -> Result<usize> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    let bold = Format::new().set_bold();
    for (c, h) in HEADERS.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, *h, &bold)?;
    }
    let mut n = 0usize;
    db.for_each_record(f, |r| {
        if n >= 1_048_575 {
            return Err(anyhow!("Excel allows at most 1,048,575 rows - narrow the filter or export as CSV"));
        }
        let row = (n + 1) as u32;
        let t = text_cells(r);
        for (c, s) in t.iter().enumerate() {
            ws.write_string(row, c as u16, s)?;
        }
        for (i, v) in [r.qty, r.gross_weight, r.net_weight, r.amount, r.unit_price].iter().enumerate() {
            ws.write_number(row, (7 + i) as u16, *v)?;
        }
        for (i, s) in text_cells_tail(r).iter().enumerate() {
            ws.write_string(row, (12 + i) as u16, s)?;
        }
        n += 1;
        Ok(())
    })?;
    ws.set_freeze_panes(1, 0)?;
    wb.save(path)?;
    Ok(n)
}
