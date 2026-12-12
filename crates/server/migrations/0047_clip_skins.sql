-- Persist the exact map given to a worker and its private provenance. Revocations must
-- invalidate finished files as well as work in flight, including admin defaults.
ALTER TABLE clip_jobs ADD COLUMN skin_map TEXT NOT NULL DEFAULT '{"v":1,"ports":[]}';
ALTER TABLE clip_jobs ADD COLUMN retail_only INTEGER NOT NULL DEFAULT 0;

CREATE TABLE clip_job_skins (
    job_id INTEGER NOT NULL REFERENCES clip_jobs(id) ON DELETE CASCADE,
    port INTEGER NOT NULL,
    skin_id INTEGER NOT NULL REFERENCES skins(id),
    account_id INTEGER NULL REFERENCES accounts(id),
    PRIMARY KEY (job_id, port)
);
CREATE INDEX clip_job_skins_account ON clip_job_skins (account_id);
CREATE INDEX clip_job_skins_skin ON clip_job_skins (skin_id);

-- Older workers received maps which were never stored. Their provenance cannot be
-- reconstructed after reports/defaults change, so replace those renders with retail.
DELETE FROM clip_job_engines WHERE job_id IN (
    SELECT id FROM clip_jobs WHERE state IN ('ready', 'rendering') AND EXISTS (SELECT 1 FROM skins)
);
UPDATE clip_jobs SET state = 'queued', reason = NULL, attempts = 0, engine = NULL,
    claimed_by = NULL, claimed_at = NULL, file = NULL, sha256 = NULL, bytes = NULL,
    poster = NULL, retail_only = 1
WHERE state IN ('ready', 'rendering') AND EXISTS (SELECT 1 FROM skins);
