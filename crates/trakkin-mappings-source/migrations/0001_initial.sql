CREATE TABLE ingestion.sources (
    source text PRIMARY KEY,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    item_count bigint NOT NULL DEFAULT 0 CHECK (item_count >= 0)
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

CREATE INDEX records_projection_cursor ON ingestion.records (
    source, revision, key
);

CREATE INDEX records_reconciliation
ON ingestion.records (source, domain, key) WHERE NOT deleted;

CREATE INDEX records_parent
ON ingestion.records (source, (metadata ->> 'parent'), key)
WHERE NOT deleted AND jsonb_typeof(metadata -> 'parent') = 'string';

CREATE VIEW ingestion.parents AS
SELECT source, key, parent, domain, revision, metadata
FROM (
    SELECT
        source,
        key,
        metadata ->> 'parent' AS parent,
        domain,
        revision,
        metadata
    FROM ingestion.records
    WHERE NOT deleted AND jsonb_typeof(metadata -> 'parent') = 'string'
) AS live
WHERE parent <> '';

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

CREATE TABLE ingestion.discovery_inventory (
    source text NOT NULL REFERENCES ingestion.sources (source),
    scope text NOT NULL,
    run text NOT NULL,
    domain text NOT NULL,
    key text NOT NULL,
    dirty boolean NOT NULL,
    reason text,
    inline_payload text,
    PRIMARY KEY (source, scope, run, domain, key)
);
CREATE INDEX discovery_inventory_work
ON ingestion.discovery_inventory (source, scope, run, domain, key) WHERE dirty;

CREATE TABLE ingestion.projection_cursor (
    source text PRIMARY KEY REFERENCES ingestion.sources (source),
    fingerprint text NOT NULL,
    revision bigint NOT NULL DEFAULT 0,
    key text,
    rebuilding boolean NOT NULL DEFAULT FALSE
);

CREATE TABLE ingestion.projections (
    source text NOT NULL,
    key text NOT NULL,
    revision bigint NOT NULL,
    state text NOT NULL,
    display_title text,
    search_terms tsvector NOT NULL,
    fields jsonb NOT NULL,
    document json NOT NULL,
    PRIMARY KEY (source, key)
);

CREATE FUNCTION ingestion.native_reference(source text, key text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT source || '://' || overlay(key PLACING '/' FROM strpos(key, ':') FOR 1)
$$;

CREATE VIEW ingestion.native_projection AS
SELECT
    p.*,
    ingestion.native_reference(source, key) AS reference
FROM ingestion.projections p;

CREATE INDEX native_projection_terms ON ingestion.projections USING gin (
    search_terms
);
CREATE INDEX native_projection_ref ON ingestion.projections (
    ingestion.native_reference(source, key)
);

CREATE VIEW ingestion.current_native AS
SELECT projection.*
FROM ingestion.native_projection projection
WHERE EXISTS (
    SELECT 1 FROM ingestion.records r
    WHERE
        (r.source, r.key, r.revision)
        = (projection.source, projection.key, projection.revision)
        AND NOT r.deleted
);
