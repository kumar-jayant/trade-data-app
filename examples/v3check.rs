// usage: cargo run --example v3check -- <copy-of-database.sqlite>
use trade_data_app::db::Db;
fn main() {
    let p = std::env::args().nth(1).expect("path");
    let db = Db::open(std::path::Path::new(&p)).unwrap();
    db.mark_unknown_companies().unwrap();
    for a in ["units", "price_kg", "incoterm", "outliers"] {
        let c = db.plan_action(a).unwrap();
        println!("{a}: {} changes", c.len());
        db.apply_action(a, &c).unwrap();
    }
    let pp = db.price_panel("", "", 0).unwrap();
    println!("price: n={} med={:.2} p25={:.2} p75={:.2} conf={}", pp.n, pp.median, pp.p25, pp.p75, pp.confidence());
    for o in db.opportunities(5, 0).unwrap() {
        println!("{} | {} | n={} sup={} | {}", o.score, o.name, o.shipments, o.suppliers, o.reason);
    }
}
