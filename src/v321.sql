ALTER TABLE enrichment ADD COLUMN batch_id TEXT NOT NULL DEFAULT '';
ALTER TABLE enrichment ADD COLUMN completed_at INTEGER;
CREATE INDEX enrichment_available ON enrichment(active, state, touched);
UPDATE enrichment SET state='Stopped' WHERE state='Failed' AND reason='Stopped' AND active=0;
UPDATE enrichment SET state='Paused' WHERE state='Queued' AND reason='Paused' AND active=0;
CREATE TABLE detail_contact_candidate (
    id INTEGER PRIMARY KEY,
    record_id INTEGER NOT NULL REFERENCES records(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    value TEXT NOT NULL,
    norm TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    company_id INTEGER,
    contact_id INTEGER,
    reviewed_at INTEGER,
    UNIQUE (record_id, kind, norm)
);
CREATE INDEX detail_candidate_status ON detail_contact_candidate(status, id);
CREATE TABLE detail_contact_scan (id INTEGER PRIMARY KEY CHECK(id=1), last_record INTEGER NOT NULL);
INSERT INTO detail_contact_scan VALUES (1, 0);
CREATE TRIGGER detail_candidate_delete AFTER DELETE ON records BEGIN
    DELETE FROM detail_contact_candidate WHERE record_id=OLD.id;
END;
CREATE TABLE desktop_schema (version INTEGER PRIMARY KEY);
INSERT INTO desktop_schema VALUES (321);
