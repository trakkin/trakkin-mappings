CREATE TYPE mappings_web.role AS ENUM ('contributor', 'maintainer', 'admin');

CREATE TABLE mappings_web.account (
    id bigint PRIMARY KEY,
    login text NOT NULL,
    role mappings_web.role NOT NULL,
    role_checked_at timestamptz NOT NULL,
    role_refresh_at timestamptz NOT NULL,
    signed_in_at timestamptz NOT NULL
);

CREATE TABLE mappings_web.session (
    hash text PRIMARY KEY,
    account bigint NOT NULL
    REFERENCES mappings_web.account(id) ON DELETE CASCADE,
    csrf text NOT NULL,
    token bytea NOT NULL,
    refresh_token bytea,
    token_expires_at timestamptz,
    expires_at timestamptz NOT NULL,
    CHECK ((refresh_token IS NULL) = (token_expires_at IS NULL))
);
CREATE INDEX session_account ON mappings_web.session (account);
CREATE INDEX session_expiry ON mappings_web.session (expires_at);

CREATE TABLE mappings_web.oauth_attempt (
    hash text PRIMARY KEY,
    destination text NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX oauth_attempt_expiry ON mappings_web.oauth_attempt (expires_at);

CREATE TABLE mappings_web.dismissal (
    account bigint NOT NULL
    REFERENCES mappings_web.account(id) ON DELETE CASCADE,
    version text COLLATE "C" NOT NULL,
    PRIMARY KEY (account, version)
);

CREATE TYPE mappings_web.pull_status AS ENUM (
    'opening', 'open', 'approved', 'changes_requested', 'changed',
    'closed', 'merged'
);

CREATE TABLE mappings_web.contribution (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account bigint NOT NULL REFERENCES mappings_web.account(id),
    repository text NOT NULL,
    instance text NOT NULL,
    base_branch text NOT NULL,
    revision text NOT NULL,
    branch text NOT NULL UNIQUE,
    pull_number bigint CHECK (pull_number > 0),
    status mappings_web.pull_status NOT NULL DEFAULT 'opening',
    UNIQUE (account, id),
    UNIQUE (repository, pull_number),
    CHECK ((pull_number IS NULL) = (status = 'opening'))
);

CREATE TABLE mappings_web.submission (
    account bigint NOT NULL,
    version bigint NOT NULL,
    contribution bigint NOT NULL,
    login text NOT NULL,
    preview text NOT NULL,
    agreement text,
    edits jsonb NOT NULL CHECK (jsonb_array_length(edits) BETWEEN 1 AND 100),
    originals jsonb NOT NULL,
    parent text NOT NULL,
    commit_id text NOT NULL,
    delivered boolean NOT NULL DEFAULT FALSE,
    submitted_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account, version),
    FOREIGN KEY (account, contribution)
    REFERENCES mappings_web.contribution(account, id)
);

CREATE INDEX submission_history ON mappings_web.submission (
    contribution, version DESC
);
CREATE INDEX submission_rate ON mappings_web.submission (account, submitted_at);

CREATE VIEW mappings_web.current_submission AS
SELECT
    c.*,
    s.version,
    s.login,
    s.edits,
    s.originals,
    s.parent,
    s.commit_id,
    s.delivered,
    s.submitted_at
FROM mappings_web.contribution AS c
INNER JOIN LATERAL (
    SELECT
        version,
        login,
        edits,
        originals,
        parent,
        commit_id,
        delivered,
        submitted_at
    FROM mappings_web.submission
    WHERE contribution = c.id
    ORDER BY version DESC LIMIT 1
) AS s ON TRUE;

CREATE TABLE mappings_web.draft (
    account bigint PRIMARY KEY
    REFERENCES mappings_web.account(id) ON DELETE CASCADE,
    version bigint NOT NULL DEFAULT 0,
    edits jsonb NOT NULL DEFAULT '[]'::jsonb,
    contribution bigint,
    FOREIGN KEY (account, contribution)
    REFERENCES mappings_web.contribution(account, id)
);
