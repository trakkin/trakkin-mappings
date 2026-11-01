CREATE TABLE discovery.queue (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    base TEXT NOT NULL,
    discovery_revision INTEGER NOT NULL,
    projections JSONB NOT NULL
);

CREATE TABLE discovery.proposal (
    id TEXT COLLATE "C" PRIMARY KEY,
    version TEXT COLLATE "C" NOT NULL UNIQUE,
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
    dependencies JSONB NOT NULL CHECK (jsonb_typeof(dependencies) = 'array')
);
