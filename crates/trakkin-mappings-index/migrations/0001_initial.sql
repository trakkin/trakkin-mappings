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
    operator TEXT NOT NULL,
    sources TEXT[] NOT NULL,
    PRIMARY KEY (generation, id)
);

CREATE INDEX assertion_meaning ON corpus.assertion (generation, meaning, id);
CREATE INDEX assertion_operator ON corpus.assertion (generation, operator, id);

CREATE TABLE corpus.native_reference (
    generation BIGINT NOT NULL,
    reference TEXT COLLATE "C" NOT NULL,
    reference_hash TEXT NOT NULL,
    mapped_sources TEXT[],
    id TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (generation, reference_hash, id),
    FOREIGN KEY (generation, id)
    REFERENCES corpus.assertion(generation, id) ON DELETE CASCADE
);

CREATE INDEX native_reference_assertion ON corpus.native_reference (
    generation, id
);
CREATE INDEX native_reference_mapped ON corpus.native_reference (
    generation, reference
) INCLUDE (mapped_sources) WHERE mapped_sources IS NOT NULL;

CREATE TABLE corpus.coverage (
    source TEXT NOT NULL,
    type TEXT NOT NULL,
    other TEXT NOT NULL,
    entries BIGINT NOT NULL,
    PRIMARY KEY (source, type, other)
);

CREATE TABLE corpus.partly_mapped (
    left_reference TEXT NOT NULL,
    right_reference TEXT NOT NULL,
    version TEXT COLLATE "C" NOT NULL,
    details JSONB NOT NULL,
    PRIMARY KEY (left_reference, right_reference)
);

CREATE VIEW corpus.mapped_entry AS
SELECT reference, mapped_sources AS sources
FROM corpus.native_reference
WHERE
    mapped_sources IS NOT NULL
    AND generation = (
        SELECT generation FROM corpus.state WHERE visible IS NOT NULL
    );
