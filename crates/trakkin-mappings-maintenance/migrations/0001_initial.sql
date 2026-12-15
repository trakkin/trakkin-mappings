CREATE TABLE maintenance.schedule (
    job TEXT PRIMARY KEY,
    expression TEXT NOT NULL,
    next_run_at TIMESTAMPTZ NOT NULL,
    retry_at TIMESTAMPTZ
);

CREATE TABLE maintenance.run (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job TEXT NOT NULL CHECK (job IN ('sync', 'index', 'corpus', 'discovery')),
    source TEXT,
    origin TEXT NOT NULL CHECK (
        origin IN ('admin', 'cli', 'schedule', 'startup')
    ),
    status TEXT NOT NULL DEFAULT 'queued'
    CHECK (
        status IN (
            'queued',
            'running',
            'finalizing',
            'cancelling',
            'cancelled',
            'succeeded',
            'failed'
        )
    ),
    scheduled_for TIMESTAMPTZ,
    queued_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    started_at TIMESTAMPTZ,
    finished_at TIMESTAMPTZ,
    progress TEXT,
    CHECK (source IS NULL OR job IN ('sync', 'index'))
);

CREATE UNIQUE INDEX run_pending ON maintenance.run (
    job, source
) NULLS NOT DISTINCT
WHERE finished_at IS NULL;

CREATE INDEX run_finished ON maintenance.run (finished_at DESC, id DESC)
WHERE finished_at IS NOT NULL;

CREATE INDEX run_success ON maintenance.run (job, finished_at DESC)
WHERE status = 'succeeded';
