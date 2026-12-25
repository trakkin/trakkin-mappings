CREATE TABLE discovery.run (
    id TEXT COLLATE "C" PRIMARY KEY,
    sink TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    candidate JSONB,
    report JSONB,
    projections JSONB GENERATED ALWAYS AS (report -> 'projections') STORED
);

CREATE INDEX run_finished ON discovery.run (finished_at);

CREATE TABLE discovery.queue (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    run TEXT NOT NULL REFERENCES discovery.run(id),
    base TEXT NOT NULL
);

CREATE TABLE discovery.proposal (
    id TEXT COLLATE "C" PRIMARY KEY,
    version TEXT COLLATE "C" NOT NULL UNIQUE,
    run TEXT NOT NULL REFERENCES discovery.run(id),
    root TEXT NOT NULL,
    counterpart TEXT NOT NULL,
    root_digest TEXT NOT NULL,
    counterpart_digest TEXT NOT NULL,
    statement TEXT NOT NULL,
    tier TEXT NOT NULL CHECK (tier IN ('commit', 'propose')),
    confidence BIGINT CHECK (confidence BETWEEN 0 AND 100),
    scope_hashes TEXT[],
    dependencies JSONB NOT NULL CHECK (jsonb_typeof(dependencies) = 'array')
);

CREATE INDEX proposal_root ON discovery.proposal (root, id);
CREATE INDEX proposal_counterpart ON discovery.proposal (counterpart, id);
CREATE INDEX proposal_tier ON discovery.proposal (tier, id);
CREATE INDEX proposal_confidence ON discovery.proposal (confidence, id)
WHERE confidence IS NOT NULL;

CREATE TABLE discovery.proposal_history (
    id TEXT COLLATE "C" NOT NULL,
    retired_by TEXT NOT NULL REFERENCES discovery.run(id),
    previous JSONB NOT NULL,
    PRIMARY KEY (id, retired_by)
);
