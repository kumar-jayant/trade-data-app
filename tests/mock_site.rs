//! End-to-end test of the scraper against a local mock of the results page
//! (3 pages x 5 rows, layui-style table and pager). Needs a Chromium: set TDA_CHROMIUM.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};
use trade_data_app::db::{Db, Filter};
use trade_data_app::scraper::{self, Event, SearchParams};
use trade_data_app::settings::Settings;

const PAGE: &str = r#"<html><body>
<script>window.appUser={isLogin:true};</script>
<form id="form_search" onsubmit="return false">
 <li class="searchForm" data-source-value="Import"><a class="active" href="javascript:;">Import</a></li>
 <li class="searchForm" data-source-value="Export"><a onclick="document.querySelector('.active').classList.remove('active');this.classList.add('active')" href="javascript:;">Export</a></li>
 <input id="search_mode" value="quick">
 <div id="form_search_quick">
  <textarea name="search[quick][product_term]"></textarea>
  <input name="search[quick][date_range][from]"><input name="search[quick][date_range][to]">
 </div>
 <button type="button" class="search-btn" id="go">Search</button>
</form>
<div class="captcha-info" style="height:90px;width:120px">Help</div><div id="out"></div>
<script>
var H=['Date','HS Code','Exporter','Importer','Detailed','Qty.','Gross Weight','Amount($)','Hidden Col'];
var page=1,total=3;
function row(p,i){var n=(p-1)*5+i;return ['2026-01-'+String(n+1).padStart(2,'0'),'1006','EXP '+n,'IMP '+n,'RICE LOT '+n,'10','1000','5000','h'+n];}
function render(){
 var th=H.map(function(h,i){return '<th data-field="'+h+'"'+(i==8?' class="layui-hide"':'')+'>'+h+'</th>';}).join('');
 var trs='';for(var i=0;i<5;i++){trs+='<tr>'+'<td data-field="0" class="layui-table-col-special"></td>'+row(page,i).map(function(c,j){return '<td data-field="'+H[j]+'"'+(j==8?' class="layui-hide"':'')+'>'+c+'</td>';}).join('')+'</tr>';}
 document.getElementById('out').innerHTML='<div class="layui-table-view" lay-id="transactionDataTable"><div class="layui-table-box"><div class="layui-table-header"><table><thead><tr><th data-field="0" class="layui-table-col-special"></th>'+th+'</tr></thead></table></div><div class="layui-table-main"><table><tbody>'+trs+'</tbody></table></div></div>'+
 '<div class="layui-laypage"><span class="layui-laypage-curr"><em></em><em>'+page+'</em></span><a class="layui-laypage-next'+(page>=total?' layui-disabled':'')+'" href="javascript:;">NEXT</a><input class="layui-laypage-skip-input" type="number" max="'+total+'" value="'+page+'"><button class="layui-laypage-skip-button" type="button">GO</button></div></div>';
 document.querySelector('.layui-laypage-next').onclick=function(){if(page===1 && !window.challenged){
   window.challenged=true;
   var el=document.createElement('div');el.id='captcha';el.setAttribute('role','dialog');el.style='width:120px;height:120px';document.body.appendChild(el);
   setTimeout(function(){el.remove()},1800);return;
 } if(page<total){setTimeout(function(){page++;render();},300);}};
 document.querySelector('.layui-laypage-skip-button').onclick=function(){var v=parseInt(document.querySelector('.layui-laypage-skip-input').value);setTimeout(function(){page=v;render();},300);};
}
document.getElementById('go').onclick=function(){setTimeout(render,500);};
</script></body></html>"#;

fn serve(body: String) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            if let Ok(mut s) = s {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let body = body.as_bytes();
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(body);
            }
        }
    });
    url
}

fn run(resume: Option<(i64, u32)>, url: &str, chromium: &str) -> (bool, String, Vec<String>) {
    let (etx, erx) = channel();
    let (_ctx, crx) = channel();
    let mut s = Settings::default();
    s.base_url = url.to_string();
    s.chromium_path = chromium.to_string();
    s.headless = true;
    s.min_delay_s = 0.1;
    s.max_delay_s = 0.2;
    let params = SearchParams {
        trade_type: "Export".into(),
        product: "rice".into(),
        date_from: "2026-01-01".into(),
        ..Default::default()
    };
    let h = scraper::start(params, resume, s, etx, crx, Arc::new(|| {}));
    let start = Instant::now();
    let mut logs = vec![];
    loop {
        match erx.recv_timeout(Duration::from_secs(1)) {
            Ok(Event::Log(l)) => logs.push(l),
            Ok(Event::NeedUser(m)) if m.contains("CAPTCHA") => logs.push(m),
            Ok(Event::NeedUser(m)) => panic!("unexpected prompt: {m}"),
            Ok(Event::Finished { ok, msg, .. }) => {
                let _ = h.join();
                return (ok, msg, logs);
            }
            _ => {}
        }
        assert!(start.elapsed() < Duration::from_secs(120), "timeout, logs: {logs:?}");
    }
}

#[test]
fn collects_all_pages_and_resumes() {
    let Ok(chromium) = std::env::var("TDA_CHROMIUM") else {
        eprintln!("TDA_CHROMIUM not set, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tda_e2e_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("TDA_DATA_DIR", &dir);
    std::env::set_var("TDA_NO_SANDBOX", "1");
    let url = serve(PAGE.to_owned());

    let (ok, msg, logs) = run(None, &url, &chromium);
    assert!(ok, "{msg} {logs:?}");
    assert!(logs.iter().any(|m| m.contains("CAPTCHA")));
    assert!(msg.contains("15 rows"), "{msg}");

    let db = Db::open(&dir.join("trade_data.sqlite")).unwrap();
    let all = Filter { include_samples: true, ..Default::default() };
    assert_eq!(db.count_records(&all).unwrap(), 15);
    let rows = db.query_records(&all, "Date", false, 20, 0).unwrap();
    assert_eq!(rows[0].exporter, "EXP 0");
    assert_eq!(rows[14].exporter, "EXP 14");
    assert_eq!(rows[0].trade_type, "Export");
    let raw = db.record_raw(rows[0].id).unwrap();
    assert!(raw.iter().any(|(k, v)| k == "Hidden Col" && v == "h0"), "{raw:?}");
    let s = &db.list_searches().unwrap()[0];
    assert_eq!((s.status.as_str(), s.pages_done, s.pages_total, s.rows), ("done", 3, 3, 15));
    assert!(logs.iter().any(|l| l.contains("search[quick][product_term] = rice")), "{logs:?}");

    // resume: pretend page 3 was never stored
    db.conn.execute("DELETE FROM records WHERE page_no=3", []).unwrap();
    db.conn.execute("UPDATE searches SET status='interrupted', pages_done=2", []).unwrap();
    let (ok, msg, _) = run(Some((s.id, 2)), &url, &chromium);
    assert!(ok, "{msg}");
    assert_eq!(db.count_records(&all).unwrap(), 15);
    let empty=serve(PAGE.replace("setTimeout(render,500);",
        r#"document.getElementById('out').innerHTML='<div class="layui-table-view" lay-id="transactionDataTable"><div class="layui-none">No data</div></div>';"#));
    let (ok,msg,logs)=run(None,&empty,&chromium);
    assert!(ok && msg.contains("No matching"),"{msg} {logs:?}");
    assert_eq!(db.list_searches().unwrap()[0].rows,0);
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
