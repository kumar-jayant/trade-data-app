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

/// Export only approved contacts. The per-value column keeps provenance
/// unambiguous when a person has phone numbers from different sources.
pub fn directory(db:&Db,leads:bool,ids:&[i64],path:&Path)->Result<usize>{
    let header=["Company","Country","Website","Score","Stage","Reason","Person","Designation","Email 1","Email 2","Email 3","Email 4","Phone 1","Phone 2","Phone 3","Source URL","Confidence","Status","Date","Source","General emails","General phones","Address","Per-value sources","Enrichment"];
    let mut rows=vec![header.iter().map(|x|x.to_string()).collect::<Vec<_>>()];
    for r in crate::enrich::list(db,leads)? {
        if !ids.is_empty() && !ids.contains(&r.id){continue}
        let all=crate::contacts::all(&db.conn,r.id)?.into_iter().filter(|v|v.status=="approved").collect::<Vec<_>>();
        let general=|k:&str|all.iter().filter(|v|v.person==0 && v.kind==k).map(|v|v.value.as_str()).collect::<Vec<_>>().join(" | ");
        let mut people=db.list_people(r.id)?;
        if people.is_empty(){people.push(Default::default())}
        for p in people {
            let vals=all.iter().filter(|v|v.person==p.id || v.person==0).collect::<Vec<_>>();
            let join=|f:fn(&crate::contacts::Value)->&str| vals.iter().map(|v|f(v)).filter(|x|!x.is_empty()).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" | ");
            let mut cells=vec![r.name.clone(),r.country.clone(),general("website"),r.score.to_string(),r.stage.clone(),r.reason.clone(),p.name,p.role];
            for (kind,limit) in [("email",4),("phone",3)] {
                let mut matches=vals.iter().filter(|v|v.kind==kind && v.person==p.id);
                for _ in 0..limit {cells.push(matches.next().map(|v|v.value.clone()).unwrap_or_default());}
            }
            cells.extend([join(|v|&v.url),join(|v|&v.confidence),join(|v|&v.status),join(|v|&v.date),join(|v|&v.source),
                general("email"),general("phone"),general("address"),serde_json::to_string(&vals)?,r.state.clone()]);
            rows.push(cells);
        }
    }
    if path.extension().is_some_and(|s|s.eq_ignore_ascii_case("csv")){
        let mut w=csv::Writer::from_path(path)?;
        for row in &rows {
            w.write_record(row.iter().map(|v|if v.trim_start().starts_with(['=','+','-','@']){format!("'{v}")}else{v.clone()}))?;
        }
        w.flush()?;
    }else{
        let mut book=Workbook::new();
        let sheet=book.add_worksheet();
        sheet.set_name(if leads{"Leads"}else{"Opportunities"})?;
        let bold=Format::new().set_bold();
        for (i,row) in rows.iter().enumerate(){
            for (j,v) in row.iter().enumerate(){
                if i==0{sheet.write_string_with_format(0,j as u16,v,&bold)?;}
                else{sheet.write_string(i as u32,j as u16,v)?;}
            }
        }
        sheet.set_freeze_panes(1,2)?;
        sheet.autofilter(0,0,(rows.len()-1) as u32,(header.len()-1) as u16)?;
        for i in 0..header.len(){sheet.set_column_width(i as u16,if i==0{38}else{24})?;}
        book.save(path)?;
    }
    Ok(rows.len()-1)
}
