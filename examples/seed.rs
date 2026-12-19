//! Fills a demo database (TDA_DATA_DIR) with the real fixture page plus synthetic rows.
use trade_data_app::db::Db;
use trade_data_app::settings::{db_path, Settings};

fn main() {
    let db = Db::open(&db_path()).unwrap();
    let s = Settings::default();
    // optional: a saved results page (kept out of git because it is real trade data)
    if let Ok(txt) = std::fs::read_to_string("tests/fixtures/results_page.json") {
        let fx: serde_json::Value = serde_json::from_str(&txt).unwrap();
        let headers: Vec<String> = fx["headers"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        let rows: Vec<Vec<String>> = fx["rows"].as_array().unwrap().iter()
            .map(|r| r.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()).collect();
        let sid = db.create_search("Import", "{\"product\":\"cereals (real page)\"}").unwrap();
        db.insert_page(sid, 1, &headers, &rows, "Import", &s).unwrap();
        db.update_search(sid, "done", 1, 1).unwrap();
    }

    // synthetic rows
    let names = ["ACME FOODS PVT LTD", "ACME FOODS PRIVATE LIMITED", "BLUE OCEAN TRADING", "BLUEOCEAN TRADING LTD", "GREEN FIELD EXPORTS",
        "SUNRISE AGRO LLC", "DHL EXPRESS", "NORTHERN GRAINS", "ASIA PULSES CO", "GLOBAL RICE HOUSE"];
    let countries = ["India (IN)", "Vietnam (VN)", "Nepal (NP)", "Thailand (TH)", "UAE (AE)", "Croatia Rep (HR)"];
    let products = [("1006", "BASMATI RICE"), ("1001", "WHEAT"), ("0713", "LENTILS"), ("1005", "MAIZE"), ("", "FOOD SAMPLES")];
    let h: Vec<String> = ["Date","HS Code","Exporter","Importer","Detailed","Qty.","Gross Weight","Exporter Location","Importer Location","Amount($)","Unit Price($) by Qty.","Net Weight","Database"].iter().map(|s| s.to_string()).collect();
    let sid2 = db.create_search("Import", "{\"product\":\"rice (demo)\"}").unwrap();
    let mut seed: u64 = 42;
    let mut rnd = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as usize };
    for page in 1..=30 {
        let mut rows = vec![];
        for _ in 0..50 {
            let p = products[rnd() % products.len()];
            let qty = 100 + rnd() % 900;
            let price = 3.0 + (rnd() % 400) as f64 / 100.0;
            let amount = if rnd() % 7 == 0 { 0.0 } else { qty as f64 * price * if rnd() % 80 == 0 { 40.0 } else { 1.0 } };
            let weight = if rnd() % 9 == 0 { 0.0 } else { qty as f64 * 12.0 };
            let month = 1 + rnd() % 12;
            rows.push(vec![format!("2026-{:02}-{:02}", month, 1 + rnd() % 27), p.0.into(),
                names[rnd() % names.len()].into(), names[rnd() % names.len()].into(), p.1.into(), qty.to_string(),
                format!("{weight:.2}"), countries[rnd() % countries.len()].into(), countries[rnd() % countries.len()].into(),
                format!("{amount:.2}"), "0.00".into(), "0.00".into(), "Global_Shipping".into()]);
        }
        db.insert_page(sid2, page, &h, &rows, if page % 2 == 0 { "Export" } else { "Import" }, &s).unwrap();
    }
    db.update_search(sid2, "done", 30, 30).unwrap();
    println!("seeded: {:?}", db.overview().unwrap());
}
