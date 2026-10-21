CREATE TABLE mappings_web.account (
    id bigint PRIMARY KEY,
    login text NOT NULL
);

CREATE TABLE mappings_web.session (
    hash text PRIMARY KEY,
    account bigint NOT NULL
    REFERENCES mappings_web.account (id) ON DELETE CASCADE,
    csrf text NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX session_account ON mappings_web.session (account);
CREATE INDEX session_expiry ON mappings_web.session (expires_at);

CREATE TABLE mappings_web.oauth_attempt (
    hash text PRIMARY KEY,
    destination text NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX oauth_attempt_expiry ON mappings_web.oauth_attempt (expires_at);
