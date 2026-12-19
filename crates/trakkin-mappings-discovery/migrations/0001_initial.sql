CREATE TABLE discovery.ruleset (
    digest TEXT COLLATE "C" PRIMARY KEY,
    files JSONB NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE discovery.run (
    id TEXT COLLATE "C" PRIMARY KEY,
    sink TEXT NOT NULL,
    ruleset TEXT COLLATE "C" NOT NULL REFERENCES discovery.ruleset (digest),
    discovery_revision INTEGER NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    candidate JSONB,
    affected TEXT [],
    report JSONB,
    projections JSONB GENERATED ALWAYS AS (report -> 'projections') STORED
);

CREATE INDEX run_finished ON discovery.run (finished_at);

CREATE TABLE discovery.queue (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    run TEXT NOT NULL REFERENCES discovery.run (id),
    base TEXT NOT NULL
);

CREATE TABLE discovery.proposal (
    id TEXT COLLATE "C" PRIMARY KEY,
    version TEXT COLLATE "C" NOT NULL UNIQUE,
    base TEXT NOT NULL,
    run TEXT NOT NULL REFERENCES discovery.run (id),
    meaning TEXT NOT NULL,
    root TEXT NOT NULL,
    counterpart TEXT NOT NULL,
    root_source TEXT NOT NULL,
    counterpart_source TEXT NOT NULL,
    root_digest TEXT NOT NULL,
    counterpart_digest TEXT NOT NULL,
    statement TEXT NOT NULL,
    rule TEXT NOT NULL,
    priority BIGINT NOT NULL,
    tier TEXT NOT NULL CHECK (tier IN ('commit', 'propose')),
    confidence BIGINT CHECK (confidence BETWEEN 0 AND 100),
    scope_hashes TEXT [],
    dependencies JSONB NOT NULL CHECK (jsonb_typeof(dependencies) = 'array')
);

CREATE INDEX proposal_root ON discovery.proposal (root, id);
CREATE INDEX proposal_counterpart ON discovery.proposal (counterpart, id);
CREATE INDEX proposal_root_source ON discovery.proposal (root_source, id);
CREATE INDEX proposal_counterpart_source ON discovery.proposal (
    counterpart_source, id
);
CREATE INDEX proposal_rule ON discovery.proposal (rule, id);
CREATE INDEX proposal_tier ON discovery.proposal (tier, id);
CREATE INDEX proposal_confidence ON discovery.proposal (confidence, id)
WHERE confidence IS NOT NULL;

CREATE TABLE discovery.proposal_history (
    id TEXT COLLATE "C" NOT NULL,
    retired_by TEXT NOT NULL REFERENCES discovery.run (id),
    previous JSONB NOT NULL,
    PRIMARY KEY (id, retired_by)
);

CREATE TABLE discovery.cache (
    kind TEXT NOT NULL,
    key TEXT COLLATE "C" NOT NULL,
    engine TEXT COLLATE "C" NOT NULL,
    inputs JSONB NOT NULL,
    value JSONB NOT NULL,
    used_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (kind, key)
);

CREATE INDEX cache_age ON discovery.cache (used_at);

CREATE TABLE discovery.selection_checkpoint (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    identity TEXT NOT NULL,
    revisions JSONB NOT NULL,
    recheck TEXT [] NOT NULL,
    as_of DATE NOT NULL,
    run TEXT NOT NULL REFERENCES discovery.run (id)
);

CREATE TABLE discovery.selected (
    id TEXT COLLATE "C" PRIMARY KEY,
    bundle TEXT NOT NULL,
    bucket TEXT GENERATED ALWAYS AS (substr(id, 8, 3)) STORED,
    label TEXT NOT NULL,
    roots TEXT [] NOT NULL,
    tier TEXT NOT NULL,
    statement TEXT NOT NULL
);

CREATE INDEX selected_roots ON discovery.selected USING gin (roots);
CREATE INDEX selected_bundle ON discovery.selected (bundle);
CREATE INDEX selected_bucket ON discovery.selected (bucket);
CREATE INDEX selected_samples ON discovery.selected (label, id);

CREATE TABLE discovery.selection_summary (
    bucket TEXT NOT NULL,
    label TEXT NOT NULL,
    total BIGINT NOT NULL,
    digest TEXT NOT NULL,
    PRIMARY KEY (bucket, label)
);

CREATE TABLE discovery.identifier_checkpoint (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    identity TEXT NOT NULL,
    revisions JSONB NOT NULL
);

CREATE TABLE discovery.identifier_pair (
    bucket TEXT COLLATE "C" NOT NULL,
    left_ref TEXT COLLATE "C" NOT NULL,
    right_ref TEXT COLLATE "C" NOT NULL,
    fields TEXT [] NOT NULL
);

CREATE INDEX identifier_bucket ON discovery.identifier_pair (bucket);
CREATE INDEX identifier_left ON discovery.identifier_pair (left_ref);
