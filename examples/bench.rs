//! Rough speed check with a million records: cargo run --release --example bench
use std::time::Instant;
use trade_data_app::db::*;
use trade_data_app::settings::Settings;

fn main() {
    let path = std::env::temp_dir().join("tda_bench.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Db::open(&path).unwrap();
    let s = Settings::default();
    let h: Vec<String> = ["Date","HS Code","Exporter","Importer","Detailed","Qty.","Gross Weight","Exporter Location","Importer Location","Amount($)","Net Weight"].iter().map(|s| s.to_string()).collect();
    let countries = ["India (IN)","Vietnam (VN)","Nepal (NP)","Thailand (TH)","UAE (AE)","China (CN)","Brazil (BR)","Egypt (EG)"];
    let mut seed: u64 = 7;
    let mut rnd = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as usize };
    let sid = db.create_search("Import", "{}").unwrap();
    let t = Instant::now();
    let pages = 20_000;
    for page in 1..=pages {
        let rows: Vec<Vec<String>> = (0..50).map(|_| {
            let qty = 10 + rnd() % 5000;
            vec![format!("2026-{:02}-{:02}", 1 + rnd() % 12, 1 + rnd() % 27), format!("{}", 1000 + rnd() % 60),
                format!("EXPORTER {} TRADING CO", rnd() % 40000), format!("IMPORTER {} LTD", rnd() % 40000),
                format!("PRODUCT {} GRADE {}", rnd() % 500, rnd() % 9), qty.to_string(), format!("{}", qty * 11),
                countries[rnd() % 8].into(), countries[rnd() % 8].into(), format!("{}", qty * (2 + rnd() % 30)), "0".into()]
        }).collect();
        db.insert_page(sid, page, &h, &rows, "Import", &s).unwrap();
    }
    println!("insert 1,000,000 rows: {:.1}s ({} companies)", t.elapsed().as_secs_f64(), db.count_companies().unwrap());
    let size = std::fs::metadata(&path).unwrap().len() as f64 / 1e9;
    println!("database size: {size:.2} GB");
    let time = |name: &str, f: &mut dyn FnMut()| { let t = Instant::now(); f(); println!("{name}: {:.2}s", t.elapsed().as_secs_f64()); };
    let all = Filter::default();
    time("first page, no filter", &mut || { db.query_records(&all, "Date", true, 100, 0).unwrap(); });
    time("count, no filter", &mut || { db.count_records(&all).unwrap(); });
    let word = Filter { text: "exporter 123".into(), ..Default::default() };
    time("keyword search + count", &mut || { db.query_records(&word, "Date", true, 100, 0).unwrap(); db.count_records(&word).unwrap(); });
    time("dashboard: top importers", &mut || { db.top(&all, Dim::Importer, Metric::Amount, 10).unwrap(); });
    time("dashboard: monthly", &mut || { db.monthly(&all).unwrap(); });
    let hs = Filter { hs: "1010".into(), ..Default::default() };
    time("product page (HS 1010): totals+top+price", &mut || { db.totals(&hs).unwrap(); db.top(&hs, Dim::Importer, Metric::Amount, 10).unwrap(); db.price_by(&hs, PriceGroup::Month, false, 60).unwrap(); db.price_outliers(&hs, false, 25).unwrap(); });
    time("company profile (id 5)", &mut || { let f = Filter { company_id: Some(5), ..Default::default() }; db.totals(&f).unwrap(); db.top(&f, Dim::Product, Metric::Amount, 10).unwrap(); });
    time("merge suggestions (80k companies)", &mut || { db.merge_suggestions(200).unwrap(); });
    let _ = std::fs::remove_file(&path);
}
