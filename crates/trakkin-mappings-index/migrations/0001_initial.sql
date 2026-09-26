CREATE TABLE corpus.state (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    instance TEXT NOT NULL,
    repository TEXT NOT NULL,
    branch TEXT NOT NULL,
    evaluator INTEGER NOT NULL,
    visible TEXT,
    observed TEXT,
    observed_at TIMESTAMPTZ,
    assertion_count BIGINT NOT NULL DEFAULT 0,
    source_counts JSONB NOT NULL DEFAULT '{}'
);

CREATE TABLE corpus.assertion (
    id TEXT COLLATE "C" PRIMARY KEY,
    record_token TEXT NOT NULL,
    meaning TEXT NOT NULL,
    path TEXT NOT NULL,
    source BYTEA NOT NULL,
    payload TEXT NOT NULL,
    statement TEXT NOT NULL,
    authored_statement TEXT NOT NULL,
    statement_terms TSVECTOR GENERATED ALWAYS AS (
        to_tsvector('simple', statement)
    ) STORED,
    operator TEXT NOT NULL,
    mode TEXT NOT NULL,
    left_sources TEXT [] NOT NULL,
    right_sources TEXT [] NOT NULL,
    shapes TEXT [] NOT NULL
);

CREATE INDEX assertion_statement ON corpus.assertion USING gin (
    statement_terms
);

CREATE TABLE corpus.native_reference (
    reference TEXT NOT NULL,
    reference_hash TEXT NOT NULL,
    native_key_hash TEXT NOT NULL,
    native_leaf_hash TEXT NOT NULL,
    id TEXT COLLATE "C" NOT NULL
    REFERENCES corpus.assertion (id) ON DELETE CASCADE,
    PRIMARY KEY (reference_hash, id)
);

CREATE INDEX native_reference_assertion ON corpus.native_reference (id);
CREATE INDEX native_reference_key ON corpus.native_reference (
    native_key_hash, id
);
CREATE INDEX native_reference_leaf ON corpus.native_reference (
    native_leaf_hash, id
);
