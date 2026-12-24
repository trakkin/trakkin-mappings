CREATE TABLE ingestion.sources (
    source text PRIMARY KEY,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    history_floor bigint NOT NULL DEFAULT 0 CHECK (
        history_floor >= 0 AND history_floor <= revision
    )
);

CREATE TABLE ingestion.payload_dictionaries (
    id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source text NOT NULL REFERENCES ingestion.sources(source),
    domain text NOT NULL,
    dictionary bytea NOT NULL,
    UNIQUE (source, domain)
);

CREATE TABLE ingestion.payloads (
    source text NOT NULL REFERENCES ingestion.sources(source),
    hash bytea NOT NULL CHECK (octet_length(hash) = 32),
    raw_size integer NOT NULL CHECK (raw_size BETWEEN 1 AND 67108864),
    dictionary_id integer REFERENCES ingestion.payload_dictionaries(id),
    payload bytea NOT NULL CHECK (octet_length(payload) BETWEEN 1 AND raw_size),
    CHECK (dictionary_id IS NULL OR octet_length(payload) < raw_size),
    PRIMARY KEY (source, hash)
);

ALTER TABLE ingestion.payloads ALTER COLUMN payload SET STORAGE EXTERNAL;

CREATE TABLE ingestion.record_contexts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    fields jsonb NOT NULL UNIQUE CHECK (jsonb_typeof(fields) = 'object')
);

CREATE TABLE ingestion.records (
    source text NOT NULL,
    key text NOT NULL CHECK (
        strpos(key, ':') > 1 AND length(key) > strpos(key, ':')
    ),
    domain text GENERATED ALWAYS AS (split_part(key, ':', 1)) STORED,
    revision bigint NOT NULL CHECK (revision > 0),
    hash bytea NOT NULL,
    deleted boolean NOT NULL,
    metadata jsonb NOT NULL CHECK (jsonb_typeof(metadata) = 'object'),
    context_id bigint REFERENCES ingestion.record_contexts(id),
    seen_run text,
    refresh_after bigint CHECK (refresh_after >= 0),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (source, key),
    FOREIGN KEY (source, hash) REFERENCES ingestion.payloads(source, hash)
);

CREATE INDEX records_payload ON ingestion.records (hash);
CREATE INDEX records_context ON ingestion.records (context_id)
WHERE context_id IS NOT NULL;
CREATE INDEX records_projection_cursor ON ingestion.records (
    source, revision, key
);

CREATE INDEX records_reconciliation
ON ingestion.records (source, domain, key) WHERE NOT deleted;

CREATE INDEX records_refresh_due
ON ingestion.records (source, domain, deleted, refresh_after, key)
WHERE refresh_after IS NOT NULL;

CREATE INDEX records_parent
ON ingestion.records (source, (metadata ->> 'parent'), key)
WHERE NOT deleted AND jsonb_typeof(metadata -> 'parent') = 'string';

CREATE TABLE ingestion.record_history (
    source text NOT NULL,
    key text NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    superseded bigint NOT NULL CHECK (superseded > revision),
    hash bytea NOT NULL,
    deleted boolean NOT NULL,
    metadata jsonb NOT NULL CHECK (jsonb_typeof(metadata) = 'object'),
    context_id bigint REFERENCES ingestion.record_contexts(id),
    recorded_at timestamptz NOT NULL,
    PRIMARY KEY (source, revision, key),
    FOREIGN KEY (source, hash) REFERENCES ingestion.payloads(source, hash)
);

CREATE INDEX record_history_retention
ON ingestion.record_history (source, superseded);
CREATE INDEX record_history_payload ON ingestion.record_history (hash);
CREATE INDEX record_history_context ON ingestion.record_history (context_id)
WHERE context_id IS NOT NULL;

CREATE VIEW ingestion.record_versions AS
SELECT source, key, revision, hash, deleted, metadata, context_id, recorded_at
FROM ingestion.records
UNION ALL
SELECT source, key, revision, hash, deleted, metadata, context_id, recorded_at
FROM ingestion.record_history;

CREATE VIEW ingestion.current_records AS
SELECT
    r.source,
    r.key,
    r.domain,
    r.revision,
    r.hash,
    r.deleted,
    r.seen_run,
    r.refresh_after,
    r.metadata || coalesce(c.fields, '{}'::jsonb) AS metadata
FROM ingestion.records r
LEFT JOIN ingestion.record_contexts c ON c.id = r.context_id;

CREATE VIEW ingestion.parents AS
SELECT source, key, parent, domain, revision, metadata
FROM (
    SELECT
        r.source,
        r.key,
        r.metadata ->> 'parent' AS parent,
        r.domain,
        r.revision,
        r.metadata || coalesce(c.fields, '{}'::jsonb) AS metadata
    FROM ingestion.records r
    LEFT JOIN ingestion.record_contexts c ON c.id = r.context_id
    WHERE NOT r.deleted AND jsonb_typeof(r.metadata -> 'parent') = 'string'
) AS live
WHERE parent <> '';

CREATE TABLE ingestion.acquisition_parent_hints (
    source text NOT NULL REFERENCES ingestion.sources(source),
    key text NOT NULL,
    parent text NOT NULL,
    PRIMARY KEY (source, key)
);

CREATE TABLE ingestion.sync_state (
    source text NOT NULL REFERENCES ingestion.sources(source),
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
    FOREIGN KEY (source, scope) REFERENCES ingestion.sync_state(
        source, scope
    )
);

CREATE TABLE ingestion.discovery_inventory (
    source text NOT NULL REFERENCES ingestion.sources(source),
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

CREATE SEQUENCE ingestion.acquisition_generation;

CREATE TABLE ingestion.acquisitions (
    source text NOT NULL REFERENCES ingestion.sources(source),
    scope text NOT NULL,
    root text NOT NULL,
    domain text GENERATED ALWAYS AS (split_part(root, ':', 1)) STORED,
    generation bigint NOT NULL DEFAULT nextval(
        'ingestion.acquisition_generation'
    ),
    token text NOT NULL,
    descriptor json NOT NULL,
    next_requirement json,
    verification bigint NOT NULL DEFAULT 0,
    required_verification bigint NOT NULL,
    verification_priority boolean GENERATED ALWAYS AS (
        starts_with(token, 'verification:')
    ) STORED,
    pending boolean NOT NULL DEFAULT TRUE,
    unfinished integer NOT NULL DEFAULT 1 CHECK (unfinished >= 0),
    scheduled_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (source, scope, root)
);

CREATE INDEX acquisitions_pending
ON ingestion.acquisitions (
    source, scope, verification_priority, scheduled_at, root
) WHERE pending;

CREATE INDEX acquisitions_ready
ON ingestion.acquisitions (source, scope, scheduled_at, root)
WHERE pending AND unfinished = 0;

CREATE INDEX acquisitions_verification
ON ingestion.acquisitions (source, scope, domain, verification, root);

CREATE TABLE ingestion.acquisition_tasks (
    source text NOT NULL,
    scope text NOT NULL,
    root text NOT NULL,
    key text NOT NULL,
    generation bigint NOT NULL,
    descriptor jsonb NOT NULL,
    result text,
    error text,
    PRIMARY KEY (source, scope, root, key),
    FOREIGN KEY (source, scope, root)
    REFERENCES ingestion.acquisitions(source, scope, root) ON DELETE CASCADE
);

CREATE INDEX acquisition_tasks_available
ON ingestion.acquisition_tasks (source, scope, root, generation, key)
WHERE result IS NULL AND error IS NULL;

CREATE TABLE ingestion.verification (
    source text NOT NULL REFERENCES ingestion.sources(source),
    scope text NOT NULL,
    requested bigint NOT NULL DEFAULT 0,
    completed bigint NOT NULL DEFAULT 0,
    cursor jsonb,
    boundary bigint,
    reason text,
    hints jsonb NOT NULL DEFAULT '[]',
    domains text[] NOT NULL DEFAULT '{}',
    last_completed_at bigint,
    PRIMARY KEY (source, scope)
);

CREATE TABLE ingestion.projection_cursor (
    source text PRIMARY KEY REFERENCES ingestion.sources(source),
    generation uuid NOT NULL DEFAULT gen_random_uuid(),
    fingerprint text NOT NULL,
    revision bigint NOT NULL DEFAULT 0,
    key text,
    rebuilding boolean NOT NULL DEFAULT FALSE
);

CREATE TABLE ingestion.field_sets (
    id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    field_types text[] NOT NULL UNIQUE
);

-- Entries only. The records inside them stay in ingestion.records.
CREATE TABLE ingestion.projections (
    projection_id bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    source text NOT NULL,
    key text NOT NULL,
    revision bigint NOT NULL,
    state text NOT NULL,
    type text,
    first_date date,
    display_title text,
    field_set_id integer NOT NULL REFERENCES ingestion.field_sets(id),
    search_terms tsvector NOT NULL,
    document bytea NOT NULL,
    PRIMARY KEY (source, key)
);

ALTER TABLE ingestion.projections
ALTER COLUMN document SET STORAGE EXTERNAL;

CREATE INDEX projection_changes
ON ingestion.projections (source, revision);
CREATE INDEX invalid_projections ON ingestion.projections (source)
WHERE state = 'invalid';
CREATE INDEX untitled_projections ON ingestion.projections (projection_id)
WHERE state = 'present' AND display_title IS NULL;
CREATE INDEX projections_recent ON ingestion.projections (
    first_date DESC NULLS LAST, projection_id DESC
) WHERE state = 'present';
CREATE INDEX projections_source_recent ON ingestion.projections (
    source, first_date DESC NULLS LAST, projection_id DESC
) WHERE state = 'present';

CREATE FUNCTION ingestion.native_reference(source text, key text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT source || '://' || overlay(key PLACING '/' FROM strpos(key, ':') FOR 1)
$$;

CREATE FUNCTION ingestion.native_id(key text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT substr(key, strpos(key, ':') + 1)
$$;

CREATE VIEW ingestion.native_projection AS
SELECT
    p.*,
    ingestion.native_reference(source, key) AS reference,
    ingestion.native_id(key) AS native_id
FROM ingestion.projections p;

CREATE INDEX native_projection_ref ON ingestion.projections (
    ingestion.native_reference(source, key)
);
CREATE INDEX native_projection_id ON ingestion.projections (
    ingestion.native_id(key)
);

CREATE FUNCTION ingestion.prefix_query(term text) RETURNS tsquery
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT string_agg(
        '''' || replace(replace(lexeme, '\', '\\'), '''', '''''') || ''':*', ' & '
    )::tsquery
    FROM unnest(to_tsvector('simple', term))
$$;

CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE INDEX native_projection_terms ON ingestion.projections USING gin (
    search_terms
);
CREATE INDEX native_projection_title ON ingestion.projections USING gin (
    lower(display_title) gin_trgm_ops
);

CREATE FUNCTION ingestion.field_types(fields jsonb) RETURNS text[]
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT coalesce(array_agg(jsonb_typeof(value) || ':' || key ORDER BY key), ARRAY[]::text[])
    FROM jsonb_each(fields)
$$;
CREATE INDEX native_projection_field_types ON ingestion.projections (
    source, type, field_set_id
);

CREATE TABLE ingestion.field_names (
    field_id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source text NOT NULL REFERENCES ingestion.sources(source),
    name text NOT NULL,
    UNIQUE (source, name)
);

CREATE TABLE ingestion.field_values (
    projection_id bigint NOT NULL
    REFERENCES ingestion.projections(projection_id) ON DELETE CASCADE,
    field_id integer NOT NULL REFERENCES ingestion.field_names(field_id),
    content text,
    amount numeric,
    PRIMARY KEY (projection_id, field_id),
    CHECK (num_nonnulls(content, amount) = 1)
);
CREATE INDEX native_field_text ON ingestion.field_values (
    field_id, lower(content)
) WHERE content IS NOT NULL;
CREATE INDEX native_field_number ON ingestion.field_values (
    field_id, amount
) WHERE amount IS NOT NULL;
CREATE INDEX native_field_pattern ON ingestion.field_values USING gin (
    lower(content) gin_trgm_ops
) WHERE content IS NOT NULL;
CREATE STATISTICS ingestion.native_field_content (MCV)
ON field_id, (lower(content)) FROM ingestion.field_values;

CREATE TABLE ingestion.item (
    source text NOT NULL,
    key text NOT NULL,
    revision bigint NOT NULL,
    reference text COLLATE "C" NOT NULL,
    kind text NOT NULL,
    media_class text NOT NULL,
    shape text NOT NULL,
    first_date date,
    last_date date,
    digest text NOT NULL,
    structure_hash text NOT NULL,
    facts jsonb NOT NULL CHECK (jsonb_typeof(facts) = 'object'),
    PRIMARY KEY (source, key),
    FOREIGN KEY (source, key)
    REFERENCES ingestion.projections(source, key) ON DELETE CASCADE
);

CREATE INDEX item_revision ON ingestion.item (source, revision);
CREATE INDEX item_reference ON ingestion.item (reference);
CREATE INDEX item_first_date ON ingestion.item (media_class, first_date);

CREATE TABLE ingestion.item_title (
    source text NOT NULL,
    key text NOT NULL,
    position integer NOT NULL,
    kind text NOT NULL,
    title text NOT NULL,
    normalized text COLLATE "C" NOT NULL,
    media_class text NOT NULL,
    first_date date,
    PRIMARY KEY (source, key, position),
    FOREIGN KEY (source, key)
    REFERENCES ingestion.item(source, key) ON DELETE CASCADE
);

CREATE INDEX item_title_normalized ON ingestion.item_title (
    normalized, media_class, first_date
) INCLUDE (source, key);

CREATE INDEX item_title_source ON ingestion.item_title (
    source, media_class, normalized
) INCLUDE (key);

CREATE INDEX item_title_native ON ingestion.item_title (
    normalized, media_class, first_date
) INCLUDE (source, key) WHERE kind = 'native';

CREATE TABLE ingestion.item_target (
    source text NOT NULL,
    key text NOT NULL,
    target text NOT NULL,
    shape text NOT NULL,
    count bigint,
    comparable boolean NOT NULL,
    complete boolean NOT NULL,
    PRIMARY KEY (source, key, target),
    FOREIGN KEY (source, key)
    REFERENCES ingestion.item(source, key) ON DELETE CASCADE
);

CREATE TABLE ingestion.item_link (
    source text NOT NULL,
    key text NOT NULL,
    reference text COLLATE "C" NOT NULL,
    field text NOT NULL,
    PRIMARY KEY (source, key, reference, field),
    FOREIGN KEY (source, key)
    REFERENCES ingestion.item(source, key) ON DELETE CASCADE
);

CREATE INDEX item_link_reference ON ingestion.item_link (reference);

CREATE TABLE ingestion.removed_identifier (
    source text NOT NULL REFERENCES ingestion.sources(source),
    reference text COLLATE "C" NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    PRIMARY KEY (source, reference)
);

CREATE INDEX removed_identifier_revision
ON ingestion.removed_identifier (source, revision);

CREATE TABLE ingestion.item_relation (
    source text NOT NULL,
    key text NOT NULL,
    position integer NOT NULL,
    kind text NOT NULL,
    label text NOT NULL,
    reference text NOT NULL,
    PRIMARY KEY (source, key, position),
    FOREIGN KEY (source, key)
    REFERENCES ingestion.item(source, key) ON DELETE CASCADE
);
CREATE INDEX sequence_neighbors ON ingestion.item_relation (reference)
WHERE kind IN ('sequel', 'prequel');

CREATE TABLE ingestion.retired_item (
    source text NOT NULL REFERENCES ingestion.sources(source),
    key text NOT NULL,
    revision bigint NOT NULL,
    reference text COLLATE "C" NOT NULL,
    media_class text NOT NULL,
    shape text NOT NULL,
    first_date date,
    titles text[] NOT NULL,
    relatives text[] NOT NULL,
    PRIMARY KEY (source, revision, key)
);

CREATE INDEX retired_item_reference ON ingestion.retired_item (
    source, reference, revision
);
