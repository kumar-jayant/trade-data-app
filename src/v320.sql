-- Applied once, inside the upgrade transaction.
ALTER TABLE contacts ADD COLUMN person_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE contacts ADD COLUMN norm TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN source TEXT NOT NULL DEFAULT 'manual';
ALTER TABLE contacts ADD COLUMN url TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN observed TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN confidence TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN status TEXT NOT NULL DEFAULT 'approved';
ALTER TABLE contacts ADD COLUMN candidate TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN designation TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN job INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS company_merge_parent ON companies(merged_into);
CREATE VIEW contact_owner AS
 WITH RECURSIVE owners(id,owner) AS (
 SELECT id,id FROM companies WHERE merged_into IS NULL AND is_unknown=0 AND upper(trim(name)) NOT IN ('','UNKNOWN','N/A','NA','-')
 UNION ALL SELECT c.id,p.owner FROM companies c JOIN owners p ON c.merged_into=p.id
 ) SELECT id,owner FROM owners;
CREATE INDEX contact_match ON contacts(company_id,kind,norm);
CREATE INDEX contacts_person ON contacts(person_id,kind,status);
CREATE TRIGGER remove_person_values AFTER DELETE ON people BEGIN
 DELETE FROM contacts WHERE company_id=old.company_id AND (person_id=old.id OR
   (kind='person' AND status='approved' AND lower(trim(value))=lower(trim(old.name))));
END;
CREATE TRIGGER rename_contact_person AFTER UPDATE OF name ON people WHEN old.name<>new.name BEGIN
 UPDATE contacts SET value=new.name,norm=lower(trim(new.name)),source='manual',url='',confidence='',observed=date('now')
   WHERE company_id=old.company_id AND kind='person' AND status='approved' AND lower(trim(value))=lower(trim(old.name));
END;
CREATE TABLE specs(record_id INTEGER PRIMARY KEY, label TEXT NOT NULL, data TEXT NOT NULL);
CREATE TRIGGER clean_specs AFTER DELETE ON records BEGIN DELETE FROM specs WHERE record_id=old.id; END;
CREATE TABLE enrichment(
 id INTEGER PRIMARY KEY AUTOINCREMENT, company INTEGER UNIQUE, state TEXT NOT NULL,
 reason TEXT DEFAULT '', last_run TEXT DEFAULT '', active INTEGER DEFAULT 1,
 page_limit INTEGER DEFAULT 5, pause_ms INTEGER DEFAULT 3000, lease TEXT DEFAULT '',
 attempt INTEGER DEFAULT 0, touched INTEGER DEFAULT 0, pages INTEGER DEFAULT 0
);
CREATE TABLE agent_requests(id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT, payload TEXT, decision TEXT DEFAULT 'pending', created INTEGER DEFAULT (unixepoch()));
CREATE TABLE contact_schema(version INTEGER PRIMARY KEY);
INSERT INTO contact_schema VALUES(320);
