CREATE TABLE ingestion.sources (
    source text PRIMARY KEY,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0)
);

CREATE TABLE ingestion.records (
    source text NOT NULL REFERENCES ingestion.sources (source),
    key text NOT NULL CHECK (
        strpos(key, ':') > 1 AND length(key) > strpos(key, ':')
    ),
    domain text GENERATED ALWAYS AS (split_part(key, ':', 1)) STORED,
    revision bigint NOT NULL CHECK (revision > 0),
    hash bytea NOT NULL CHECK (octet_length(hash) = 32),
    payload json NOT NULL,
    deleted boolean NOT NULL,
    metadata jsonb NOT NULL CHECK (jsonb_typeof(metadata) = 'object'),
    seen_run text,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (source, key)
);

CREATE INDEX records_reconciliation
ON ingestion.records (source, domain, key) WHERE NOT deleted;

CREATE TABLE ingestion.sync_state (
    source text NOT NULL REFERENCES ingestion.sources (source),
    scope text NOT NULL,
    value jsonb NOT NULL,
    PRIMARY KEY (source, scope)
);

CREATE TABLE ingestion.pending_discovery (
    source text NOT NULL,
    scope text NOT NULL,
    run text NOT NULL,
    position bigint NOT NULL,
    payload text NOT NULL,
    PRIMARY KEY (source, scope, run, position),
    FOREIGN KEY (source, scope) REFERENCES ingestion.sync_state (
        source, scope
    )
);

