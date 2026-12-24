CREATE TABLE changelog.day (
    day DATE PRIMARY KEY,
    base TEXT,
    target TEXT NOT NULL
);

CREATE TABLE changelog.mapping (
    day DATE NOT NULL REFERENCES changelog.day(day) ON DELETE CASCADE,
    sources TEXT COLLATE "C" NOT NULL,
    added BIGINT NOT NULL,
    updated BIGINT NOT NULL,
    removed BIGINT NOT NULL,
    shards TEXT[] NOT NULL,
    shard_added INTEGER[] NOT NULL,
    shard_updated INTEGER[] NOT NULL,
    shard_removed INTEGER[] NOT NULL,
    PRIMARY KEY (day, sources)
);

CREATE TABLE changelog.entry (
    day DATE NOT NULL,
    source TEXT NOT NULL,
    added BIGINT NOT NULL,
    updated BIGINT NOT NULL,
    removed BIGINT NOT NULL,
    complete BOOLEAN NOT NULL,
    PRIMARY KEY (day, source)
);

CREATE TABLE changelog.source (
    source TEXT PRIMARY KEY,
    revision BIGINT NOT NULL DEFAULT 0
);
