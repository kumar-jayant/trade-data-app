CREATE TABLE IF NOT EXISTS companion (
 company_id INTEGER PRIMARY KEY,
 remote_id TEXT UNIQUE NOT NULL DEFAULT (lower(hex(randomblob(16)))),
 version INTEGER NOT NULL DEFAULT 0,
 baseline TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS pairing (singleton INTEGER PRIMARY KEY CHECK(singleton=1), owner TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS tasks_by_company ON tasks(company_id);
CREATE INDEX IF NOT EXISTS activities_by_company ON activities(company_id);
CREATE INDEX IF NOT EXISTS people_by_company ON people(company_id);
CREATE VIEW IF NOT EXISTS direction_review AS
 SELECT id,search_id,trade_type,json_extract(raw_json,'$."Import & Export"') AS source
 FROM records WHERE json_valid(raw_json) AND source IN ('Import','Export') AND source<>trade_type;
CREATE VIEW IF NOT EXISTS repeated_rows AS
 SELECT id FROM (SELECT id,row_number() OVER (PARTITION BY raw_json ORDER BY id) AS rn
 FROM records WHERE length(raw_json)>2) WHERE rn>1;
CREATE TABLE IF NOT EXISTS td_local (
 id INTEGER PRIMARY KEY CHECK(id=1), source TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
 workspace TEXT
);
INSERT OR IGNORE INTO td_local(id) VALUES(1);
