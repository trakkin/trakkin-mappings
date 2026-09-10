CREATE TABLE corpus.state (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    instance TEXT NOT NULL,
    evaluator INTEGER NOT NULL,
    visible TEXT NOT NULL,
    assertion_count BIGINT NOT NULL
);

CREATE TABLE corpus.assertion (
    id TEXT COLLATE "C" PRIMARY KEY,
    record_token TEXT NOT NULL,
    meaning TEXT NOT NULL,
    path TEXT NOT NULL,
    source BYTEA NOT NULL,
    payload TEXT NOT NULL
);

