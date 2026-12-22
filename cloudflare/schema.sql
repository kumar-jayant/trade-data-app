-- One private Worker and D1 database per business.
CREATE TABLE IF NOT EXISTS td_meta (
 id INTEGER PRIMARY KEY CHECK(id=1), workspace TEXT NOT NULL,
 source TEXT, current_backup TEXT, previous_backup TEXT,
 changed TEXT, state TEXT, saved_at TEXT
);
INSERT OR IGNORE INTO td_meta(id,workspace) VALUES(1,lower(hex(randomblob(16))));
CREATE TABLE IF NOT EXISTS td_leads (
 key TEXT PRIMARY KEY, rev INTEGER NOT NULL, body TEXT NOT NULL CHECK(json_valid(body))
);
CREATE TABLE IF NOT EXISTS td_devices (token TEXT PRIMARY KEY, registered INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS td_backup (
 generation TEXT NOT NULL, part INTEGER NOT NULL, bytes BLOB NOT NULL,
 PRIMARY KEY(generation,part)
);
CREATE TABLE IF NOT EXISTS td_shipments (
 generation TEXT NOT NULL, id INTEGER NOT NULL, data TEXT NOT NULL CHECK(json_valid(data)),
 PRIMARY KEY(generation,id)
);
CREATE VIEW IF NOT EXISTS trade_records AS SELECT id, data,
 json_extract(data,'$.trade_date') AS trade_date,
 json_extract(data,'$.trade_type') AS search_direction,
 json_extract(data,'$.hs_code') AS hs_code,
 json_extract(data,'$.exporter') AS exporter,
 json_extract(data,'$.importer') AS importer,
 json_extract(data,'$.amount') AS amount
 FROM td_shipments WHERE generation=(SELECT current_backup FROM td_meta WHERE id=1);
