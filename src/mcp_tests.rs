use crate::{
    commands::{Browser, Permissions, Service},
    db::Db,
    enrich, mcp,
};
use serde_json::{json, Value};
use std::path::PathBuf;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("trade-mcp-test-{:032x}", rand::random::<u128>()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn request(
    client: &reqwest::Client,
    connection: &mcp::Connection,
    id: i64,
    method: &str,
    params: Value,
) -> Value {
    let response = client
        .post(connection.endpoint())
        .bearer_auth(connection.token())
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25")
        .json(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let result = response.json::<Value>().await.unwrap();
    assert_eq!(result["id"], id);
    result
}

async fn run(
    client: &reqwest::Client,
    connection: &mcp::Connection,
    command: &str,
    args: Value,
) -> Result<Value, String> {
    let outcome = request(
        client,
        connection,
        3,
        "tools/call",
        json!({"name":"trade_command","arguments":{"command":command,"args":args}}),
    )
    .await;
    let text = outcome["result"]["content"][0]["text"].as_str().unwrap();
    if outcome["result"]["isError"] == true {
        Err(text.to_string())
    } else {
        Ok(serde_json::from_str(text).unwrap())
    }
}

#[tokio::test]
async fn desktop_console_and_mcp_share_records_contacts_logs_and_enrichment() {
    let fixture = Fixture::new();
    let path = fixture.0.join("trade.sqlite");
    let database = Db::open(&path).unwrap();
    let search = database.create_search("Import", "{}").unwrap();
    let headers = [
        "Date",
        "Importer",
        "Exporter",
        "Importer Location",
        "Exporter Location",
        "HS Code",
        "Amount($)",
        "Net Weight",
        "Detailed",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    let rows = [
        [
            "2026-01-10",
            "Example Buyer",
            "Example Supplier",
            "India",
            "Japan",
            "1006",
            "1000",
            "120",
            "Contact",
        ],
        [
            "2026-02-10",
            "Example Buyer",
            "Example Supplier",
            "India",
            "Japan",
            "1006",
            "2000",
            "150",
            "Contact",
        ],
    ]
    .into_iter()
    .map(|row| row.into_iter().map(String::from).collect())
    .collect::<Vec<_>>();
    database
        .insert_page(
            search,
            1,
            &headers,
            &rows,
            "Import",
            &crate::settings::Settings::default(),
        )
        .unwrap();
    let id = database
        .list_companies("Example Buyer", false, 10, 0)
        .unwrap()[0]
        .id;
    database
        .manual_value(id, 0, 0, "email", "buyer@example.com")
        .unwrap();
    database
        .manual_value(id, 0, 0, "phone", "+911234567890")
        .unwrap();
    assert_eq!(
        enrich::queue(&database, &[id], enrich::Config::default()).unwrap(),
        1
    );
    std::fs::write(fixture.0.join("activity.jsonl"),format!("{}\n",json!({
        "id":"fixture","time":"2026-02-10T00:00:00Z","version":"3.2.2","session":"fixture",
        "module":"enrichment","action":"queued","success":true,"count":1,"duration_ms":null,"code":null,
    }))).unwrap();
    let service=Service::new(path.clone(),Browser::default()).with_fixture_page(json!({
        "source_url":"https://example.com/","untrusted_text":"Example Buyer · India · Company website at https://example.com/"
    }));
    let client = reqwest::Client::new();
    let inaccessible = mcp::Connection::start(service.clone(), Permissions::default()).unwrap();
    assert!(run(
        &client,
        &inaccessible,
        "contact.list",
        json!({"company_id":id})
    )
    .await
    .unwrap_err()
    .contains("CONTACT_ACCESS"));
    assert!(run(&client, &inaccessible, "logs.list", json!({}))
        .await
        .unwrap_err()
        .contains("LOG_ACCESS"));
    drop(inaccessible);
    let connection = mcp::Connection::start(
        service.clone(),
        Permissions {
            contacts: true,
            logs: true,
            controls: false,
        },
    )
    .unwrap();
    let unauthorized = client
        .post(connection.endpoint())
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), 401);
    let foreign = client
        .post(connection.endpoint())
        .bearer_auth(connection.token())
        .header("origin", "https://example.com")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), 403);
    let initialized = request(
        &client,
        &connection,
        1,
        "initialize",
        json!({"protocolVersion":"2025-11-25"}),
    )
    .await;
    assert_eq!(initialized["result"]["serverInfo"]["version"], "3.2.2");
    let tools = request(&client, &connection, 2, "tools/list", json!({})).await;
    assert_eq!(tools["result"]["tools"][0]["name"], "trade_command");
    let args = json!({"sort":"Date","order":"asc","fields":["id","trade_date"],"limit":2});
    let cli = service
        .execute("record.list", args.clone(), Permissions::DESKTOP)
        .unwrap();
    let mcp = run(&client, &connection, "record.list", args)
        .await
        .unwrap();
    assert_eq!(cli, mcp);
    let records = mcp["items"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert!(records[0]["trade_date"].as_str() < records[1]["trade_date"].as_str());
    assert_eq!(
        run(&client, &connection, "company.get", json!({"id":id}))
            .await
            .unwrap()["name"],
        "Example Buyer"
    );
    let contacts = run(
        &client,
        &connection,
        "contact.list",
        json!({"company_id":id,"fields":["kind","value"]}),
    )
    .await
    .unwrap();
    assert_eq!(contacts["items"].as_array().unwrap().len(), 2);
    assert_eq!(contacts["items"][0]["value"], "buyer@example.com");
    assert_eq!(contacts["items"][1]["value"], "+911234567890");
    assert_eq!(
        run(
            &client,
            &connection,
            "logs.list",
            json!({"module":"enrichment"})
        )
        .await
        .unwrap()["items"][0]["action"],
        "queued"
    );

    let jobs = run(
        &client,
        &connection,
        "enrich.next",
        json!({"scope":"opportunity"}),
    )
    .await
    .unwrap();
    let lease = jobs["items"][0]["job_id"].as_str().unwrap();
    assert_eq!(jobs["items"][0]["company_id"], id);
    let source = run(
        &client,
        &connection,
        "enrich.page",
        json!({"job_id":lease,"url":"https://example.com/"}),
    )
    .await
    .unwrap();
    assert_eq!(source["source_url"], "https://example.com/");
    let submitted=run(&client,&connection,"enrich.submit",json!({"job_id":lease,"result":{
        "name":"Example Buyer","country":"India","match_by":"unknown","evidence":"",
        "values":[{"kind":"website","value":"https://example.com/","source_url":"https://example.com/","source_type":"official"}]
    }})).await.unwrap();
    assert_eq!(submitted["state"], "Needs check");
    let pending = run(
        &client,
        &connection,
        "contact.list",
        json!({"company_id":id,"status":"pending"}),
    )
    .await
    .unwrap();
    assert_eq!(pending["items"][0]["value"], "https://example.com/");
    let pending_id = pending["items"][0]["id"].clone();
    let request = run(
        &client,
        &connection,
        "approval.request",
        json!({"operation":"enrich.review",
        "arguments":{"company_id":id,"contact_id":pending_id,"approve":true}}),
    )
    .await
    .unwrap();
    assert_eq!(request["status"], "approval required");
    let from_review = crate::contacts::all(&database.conn, id).unwrap();
    assert!(from_review
        .iter()
        .any(|contact| contact.kind == "website" && contact.status == "pending"));
    assert!(!from_review
        .iter()
        .any(|contact| contact.kind == "website" && contact.status == "approved"));
}
