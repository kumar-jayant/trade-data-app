//! Local hints. Never use a descriptive contact as evidence of company ownership.
use anyhow::Result;
use regex::Regex;
use std::{collections::BTreeSet,sync::LazyLock};
use rusqlite::{params,Connection};
static RULES:LazyLock<Vec<(&str,Regex)>>=LazyLock::new(||[
 ("form",r"\b(?:PARBOILED|SELLA|SELA|STEAM(?:ED)?|BROWN|ORGANIC|RAW RICE|ANHYDROUS|MONOHYDRATE|GRANULAR|POWDER)\b"),
 ("grade",r"\b(?:[A-Z0-9-]{1,14} GRADE|GRADE [A-Z0-9-]{1,12}|PREMIUM|ULSI|EXTRA LONG GRAIN)\b"),
 ("pack",r"\b(?:\d+\s*[X*]\s*)?\d+(?:\.\d+)?\s*(?:KGS?|LBS?|G|GRAMS?|KGMS?)\s*(?:BAGS?|POUCH(?:ES)?|SACKS?|PACKS?|CARTONS?|DRUMS?|TINS?)\b"),
 ("pack",r"\b(?:PACKED IN|PACKING|PACK SIZE|BAGS? OF|POUCH(?:ES)? OF)\s*:?\s*((?:\d+\s*[X*]\s*)?\d+(?:\.\d+)?\s*(?:KGS?|LBS?|G|GRAMS?))\b"),
 ("packaging",r"\b(?:BAGS?|POUCH(?:ES)?|SACKS?|CARTONS?|DRUMS?|TINS?)\b"),
 ("crop",r"\bCROP(?: YEAR)?\s*[:/-]?\s*(20\d\d(?:[-/]\d{2,4})?)\b"),
 ("brand",r"\bBRAND(?: NAME)?\s*[:=-]\s*([A-Z0-9&.' ]{2,35})"),
 ("brand",r"\b([A-Z][A-Z0-9]{2,18}) BRAND\b"),
 ("manufacturer",r"\b(?:MANUFACTURED BY|MANUFACTURER\s*[:=])\s*([A-Z0-9&.' ]{3,58})"),
 ("origin",r"\b(?:COUNTRY OF ORIGIN|ORIGIN|MADE IN)\s*[:=-]?\s*([A-Z]{3,18})\b"),
 ("origin",r"\b(PAKISTANI|INDIAN|VIETNAMESE|THAI) (?:\d{4} )?(?:BASMATI|RICE)\b"),
 ("quality",r"\b(?:PROTEIN|PURITY|MOISTURE|BROKEN|CONCENTRATION|HNO3|NITRIC ACID|ASSAY)\s*(?:MIN|MAX)?[\s:.=-]*\d{1,3}(?:\.\d+)?\s*(?:%|PCT|PERCENT)(?:\s*(?:MIN|MAX))?"),
 ("quality",r"\b\d{1,3}(?:\.\d+)?\s*(?:%|PCT|PERCENT)\s*(?:BRK|BROKEN|PURITY|PROTEIN|MOISTURE|CONCENTRATION|HNO3|NITRIC ACID)\b"),
 ("email hint",r"\b[A-Z0-9_.+%-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b"),
 ("phone hint",r"\b(?:TEL(?:EPHONE)?|PHONE|MOBILE|WHATSAPP)[\s:.]*([+]?[0-9][0-9 ().-]{6,19})"),
 ("website hint",r"(?:HTTPS?://|WWW\.)[A-Z0-9.-]+\.[A-Z]{2,}\b"),
].into_iter().map(|(k,re)|(k,Regex::new(re).unwrap())).collect());
static NON:LazyLock<Regex>=LazyLock::new(||Regex::new(r"\bNON[-\s]*BASMATI\b").unwrap());
static VAR:LazyLock<Regex>=LazyLock::new(||Regex::new(r"\b(?:1121|1509|1718|1401|1885|PUSA|TRADITIONAL)\b").unwrap());

pub fn parse(detail:&str)->Vec<String>{
    let text=detail.to_uppercase();
    let mut tags=BTreeSet::new();
    if NON.is_match(&text) {tags.insert("Non-Basmati".to_owned());}
    let rest=NON.replace_all(&text,"");
    if rest.contains("BASMATI") {
        if tags.is_empty(){
            tags.insert("Basmati".into());
            for m in VAR.find_iter(&rest) { tags.insert(format!("variety {}",m.as_str())); }
        } else {tags.insert("mixed description • review".into());}
    }
    for name in ["CORN GLUTEN MEAL","CORN GLUTEN FEED","MAIZE DDGS","CITRIC ACID","NITRIC ACID","EGGSHELL MEMBRANE","EGG SHELL POWDER"] {
        if text.contains(name){tags.insert(name.to_string());}
    }
    if text.contains("EGG SHELL") && ["FOOTWEAR","PAINT","SHOES","PANELLING"].iter().any(|w|text.contains(w)){
        tags.insert("possible colour match • review".into());
    }
    for (k,re) in RULES.iter() {
        for m in re.captures_iter(&text).take(5){
            let found=m.get(1).unwrap_or_else(||m.get(0).unwrap()).as_str().trim();
            if !found.is_empty() {tags.insert(format!("{k} {found}"));}
        }
    }
    tags.into_iter().collect()
}
pub fn index(c:&Connection,page:Option<(i64,i64)>)->Result<()> {
    let (sid,p)=page.unwrap_or((0,0));
    let mut q=c.prepare(if sid==0 {"SELECT id,detail FROM records WHERE detail IS NOT NULL AND ?1=0 AND ?2=0"}else{"SELECT id,detail FROM records WHERE search_id=?1 AND page_no=?2 AND detail IS NOT NULL"})?;
    let mut save=c.prepare("INSERT OR REPLACE INTO specs(record_id,label,data) VALUES(?,?,?)")?;
    let mut rows=q.query([sid,p])?;
    while let Some(row)=rows.next()? {
        let tags=parse(&row.get::<_,String>(1)?);
        save.execute(params![row.get::<_,i64>(0)?,tags.join(" | "),serde_json::to_string(&tags)?])?;
    }
    Ok(())
}
pub fn buyer(c:&Connection,id:i64)->Result<String>{
    let mut q=c.prepare("SELECT j.value,count(*),round(avg(case when r.pkg>0 AND r.price_flag=0 THEN r.pkg end),3)
      FROM records r JOIN specs s ON r.id=s.record_id JOIN json_each(s.data) j
      WHERE r.importer_co=? AND r.hidden=0 AND r.is_sample=0 AND j.value NOT LIKE '%hint %'
      GROUP BY j.value ORDER BY 2 DESC,1 LIMIT 10")?;
    let tags=q.query_map([id],|r|Ok(format!("{} ×{}{}",r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<f64>>(2)?.map(|v|format!(" (USD {v}/kg)")).unwrap_or_default())))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(tags.join(" • "))
}
#[test]
fn specification_hints(){
    let s=parse("1121 basmati sella rice 5PCT BRK 20kg bags Crop year 2025 protein 60PCT MIN").join(" ");
    for word in ["1121","SELLA","BRK","20KG","2025","PROTEIN"] {assert!(s.contains(word));}
    assert!(!parse("Non-basmati rice 1121").iter().any(|x|x.starts_with("variety")||x=="Basmati"));
    assert!(parse("Egg shell paint").join(" ").contains("review"));
}
