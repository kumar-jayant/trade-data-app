use crate::db::{Db, Change};
use anyhow::Result;
use chrono::{Duration,NaiveDate};
use rusqlite::params;
use std::collections::BTreeMap;

impl Db {
    pub fn audit(&self) -> Result<String> {
        let (copies,mismatches):(i64,i64) = self.conn.query_row(
            "SELECT (SELECT count(*) FROM repeated_rows),(SELECT count(*) FROM direction_review)",
            [], |r| Ok((r.get(0)?,r.get(1)?)))?;
        Ok(format!("{copies} repeated source rows. {mismatches} Import/Export differences. Check source direction before targeting buyers."))
    }

    pub fn review_repeats(&self) -> Result<Vec<Change>> {
        let mut q = self.conn.prepare("SELECT id FROM records WHERE hidden=0 AND id IN (SELECT id FROM repeated_rows)")?;
        let changes = q.query_map([], |r| Ok((r.get(0)?,"hidden".into(),"0".into(),"2".into())))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(changes)
    }

    pub fn signals(&self, company:i64) -> Result<String> {
        let mut q = self.conn.prepare("SELECT DISTINCT trade_date FROM records WHERE importer_co=?1 AND hidden=0 AND is_sample=0 ORDER BY trade_date DESC LIMIT 13")?;
        let dates = q.query_map([company], |r| r.get::<_,String>(0))?
            .filter_map(|x| NaiveDate::parse_from_str(&x.ok()?,"%Y-%m-%d").ok()).collect::<Vec<_>>();
        let Some(last) = dates.first() else {return Ok("No dated purchases".into())};
        let age = (chrono::Local::now().date_naive() - *last).num_days();
        let label = if age>180 {"Inactive for over 180 days"} else if dates.len()==1 && age<=30 {"New in collected data"} else {"Active in collected data"};
        Ok(match next_date(&dates) {
            Some(d) => format!("{label} • Estimated next purchase {d} (median interval across {} dates)",dates.len()),
            None => format!("{label} • Need 3 purchase dates for an estimate"),
        })
    }

    pub fn country_prices(&self, product:i64) -> Result<Vec<(String,usize,f64)>> {
        let mut q = self.conn.prepare("SELECT importer_country,pkg FROM records WHERE product_id=?1 AND hidden=0 AND is_sample=0 AND price_flag=0 AND pkg>0 ORDER BY pkg")?;
        let mut groups:BTreeMap<String,Vec<f64>> = BTreeMap::new();
        for row in q.query_map([product], |r| Ok((r.get::<_,String>(0)?,r.get::<_,f64>(1)?)))? {
            let (country,price)=row?;
            groups.entry(country).or_default().push(price);
        }
        Ok(groups.into_iter().map(|(c,v)| (c,v.len(),crate::db::quantile(&v,0.5))).collect())
    }

    pub fn add_selected(&self, ids:&[i64]) -> Result<()> {
        let tx=self.conn.unchecked_transaction()?;
        for id in ids { self.add_to_crm(*id)?; }
        tx.commit()?;
        Ok(())
    }

    pub fn schedule(&self,id:i64,due:&str,note:&str) -> Result<()> {
        let date=NaiveDate::parse_from_str(due,"%Y-%m-%d")?.to_string();
        let tx=self.conn.unchecked_transaction()?;
        tx.execute("INSERT INTO tasks(company_id,due,note) VALUES(?1,?2,?3)",params![id,date,note])?;
        self.log_activity(id,"Follow-up scheduled",&format!("{date}  {note}"))?;
        tx.commit()?;
        Ok(())
    }
}

fn next_date(dates:&[NaiveDate]) -> Option<NaiveDate> {
    if dates.len()<3 {return None;}
    let mut gaps=dates.windows(2).map(|p|(p[0]-p[1]).num_days() as f64).collect::<Vec<_>>();
    gaps.sort_by(f64::total_cmp);
    dates[0].checked_add_signed(Duration::days(crate::db::quantile(&gaps,0.5).round() as i64))
}

#[test]
fn median_forecast_needs_history() {
    let dates=[21,11,1].map(|d|NaiveDate::from_ymd_opt(2026,1,d).unwrap());
    assert!(next_date(&dates[..2]).is_none());
    assert_eq!(next_date(&dates).unwrap().to_string(),"2026-01-31");
}
