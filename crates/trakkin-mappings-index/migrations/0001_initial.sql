CREATE SEQUENCE corpus.generation;

CREATE TABLE corpus.state (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    instance TEXT NOT NULL,
    repository TEXT NOT NULL,
    branch TEXT NOT NULL,
    evaluator INTEGER NOT NULL,
    visible TEXT,
    agreement_title TEXT,
    agreement_url TEXT,
    generation BIGINT NOT NULL DEFAULT 0,
    observed TEXT,
    observed_at TIMESTAMPTZ,
    assertion_count BIGINT NOT NULL DEFAULT 0,
    source_counts JSONB NOT NULL DEFAULT '{}',
    CHECK ((agreement_title IS NULL) = (agreement_url IS NULL))
);

CREATE TABLE corpus.revision (
    generation BIGINT NOT NULL,
    commit_id TEXT NOT NULL,
    ordinal BIGINT GENERATED ALWAYS AS IDENTITY,
    PRIMARY KEY (generation, commit_id)
);

CREATE TABLE corpus.reference_change (
    generation BIGINT NOT NULL,
    reference_hash TEXT NOT NULL,
    ordinal BIGINT NOT NULL,
    PRIMARY KEY (generation, reference_hash)
);

CREATE TABLE corpus.rebuild (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    generation BIGINT NOT NULL DEFAULT nextval('corpus.generation'),
    target TEXT NOT NULL,
    evaluator INTEGER NOT NULL,
    expected TEXT,
    cursor TEXT COLLATE "C",
    written BIGINT NOT NULL DEFAULT 0,
    source_counts JSONB NOT NULL DEFAULT '{}'
);

CREATE TABLE corpus.assertion (
    generation BIGINT NOT NULL,
    id TEXT COLLATE "C" NOT NULL,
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
    shapes TEXT [] NOT NULL,
    targets TEXT [] NOT NULL,
    PRIMARY KEY (generation, id)
);

CREATE INDEX assertion_path ON corpus.assertion (generation, path);
CREATE INDEX assertion_meaning ON corpus.assertion (generation, meaning, id);
CREATE INDEX assertion_operator ON corpus.assertion (generation, operator, id);
CREATE INDEX assertion_mode ON corpus.assertion (generation, mode, id);
CREATE INDEX assertion_statement ON corpus.assertion USING gin (
    statement_terms
);
CREATE INDEX assertion_left_sources ON corpus.assertion USING gin (
    left_sources
);
CREATE INDEX assertion_right_sources ON corpus.assertion USING gin (
    right_sources
);
CREATE INDEX assertion_shapes ON corpus.assertion USING gin (shapes);
CREATE INDEX assertion_targets ON corpus.assertion USING gin (targets);

CREATE TABLE corpus.native_reference (
    generation BIGINT NOT NULL,
    reference TEXT NOT NULL,
    reference_hash TEXT NOT NULL,
    native_key_hash TEXT NOT NULL,
    native_leaf_hash TEXT NOT NULL,
    authored BOOLEAN NOT NULL,
    whole BOOLEAN NOT NULL,
    id TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (generation, reference_hash, id),
    FOREIGN KEY (generation, id)
    REFERENCES corpus.assertion (generation, id) ON DELETE CASCADE
);

CREATE INDEX native_reference_assertion ON corpus.native_reference (
    generation, id
);
CREATE INDEX native_reference_key ON corpus.native_reference (
    generation, native_key_hash, id
);
CREATE INDEX native_reference_leaf ON corpus.native_reference (
    generation, native_leaf_hash, id
);
CREATE INDEX native_reference_coverage ON corpus.native_reference (
    generation, reference_hash
) WHERE whole;

CREATE TABLE corpus.anonymous_interval (
    generation BIGINT NOT NULL,
    id TEXT COLLATE "C" NOT NULL,
    root_hash TEXT NOT NULL,
    axis_hash TEXT NOT NULL,
    lower_n NUMERIC NOT NULL,
    lower_d NUMERIC NOT NULL,
    upper_n NUMERIC,
    upper_d NUMERIC,
    CHECK ((upper_n IS NULL) = (upper_d IS NULL)),
    FOREIGN KEY (generation, id)
    REFERENCES corpus.assertion (generation, id) ON DELETE CASCADE
);

CREATE INDEX anonymous_interval_axis ON corpus.anonymous_interval (
    generation, root_hash, axis_hash, id
);
CREATE INDEX anonymous_interval_assertion ON corpus.anonymous_interval (
    generation, id
);
