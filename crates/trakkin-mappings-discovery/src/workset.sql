WITH wave AS MATERIALIZED (
    SELECT i.* FROM ingestion.item AS i
    WHERE i.reference = any($1) AND i.source = any($2)
),

retired AS MATERIALIZED (
    SELECT old.* FROM ingestion.retired_item AS old
    WHERE
        old.source = any($2) AND old.reference = any($1)
        AND old.revision > ($3::jsonb ->> old.source)::bigint
),

titles AS MATERIALIZED (
    SELECT t.normalized, w.media_class, w.shape
    FROM wave AS w INNER JOIN ingestion.item_title AS t USING (source, key)
    WHERE length(t.normalized) >= 3
    UNION
    SELECT unnest(titles) AS normalized, media_class, shape FROM retired
),

dates AS (
    SELECT media_class, first_date FROM wave
    UNION
    SELECT media_class, first_date FROM retired
),

seeds AS (
    SELECT $1::text [] AS refs
),

neighbors AS (
    SELECT parent AS reference FROM wave
    UNION ALL
    SELECT parent FROM retired
    UNION ALL
    SELECT unnest(relatives) AS reference FROM retired
    UNION ALL
    SELECT reference FROM ingestion.item WHERE parent = any($1)
    UNION ALL
    SELECT l.reference FROM ingestion.item_link AS l
    INNER JOIN wave USING (source, key)
    UNION ALL
    SELECT i.reference FROM ingestion.item_link AS l
    INNER JOIN ingestion.item AS i USING (source, key)
    WHERE l.reference = any($1)
    UNION ALL
    SELECT r.reference FROM ingestion.item_relation AS r
    INNER JOIN wave USING (source, key)
    WHERE r.kind IN ('sequel', 'prequel')
    UNION ALL
    SELECT i.reference FROM ingestion.item_relation AS r
    INNER JOIN ingestion.item AS i USING (source, key)
    WHERE r.reference = any($1) AND r.kind IN ('sequel', 'prequel')
    UNION ALL
    SELECT i.reference FROM titles
    INNER JOIN ingestion.item_title USING (normalized, media_class)
    INNER JOIN ingestion.item AS i USING (source, key)
    UNION ALL
    SELECT i.reference FROM titles AS t
    INNER JOIN ingestion.item_title AS peer
        ON
            t.media_class = peer.media_class
            AND peer.normalized > t.normalized
            AND peer.normalized < t.normalized || chr(1114111)
    INNER JOIN ingestion.item AS i USING (source, key)
    WHERE t.shape = 'container' AND length(t.normalized) >= 4
    UNION ALL
    SELECT i.reference FROM titles AS t
    CROSS JOIN LATERAL generate_series(4, length(t.normalized) - 1) AS n (size)
    INNER JOIN ingestion.item_title AS peer
        ON
            t.media_class = peer.media_class
            AND peer.normalized = left(t.normalized, n.size)
    INNER JOIN ingestion.item AS i USING (source, key)
    WHERE i.shape = 'container'
    UNION ALL
    SELECT i.reference FROM dates AS d
    INNER JOIN ingestion.item AS i
        ON
            i.media_class = d.media_class
            AND i.first_date BETWEEN d.first_date - 2 AND d.first_date + 2
    WHERE
        i.parent IS null
        AND jsonb_exists_any(i.facts -> 'tags', $4::text [])
    UNION ALL
    SELECT unnest(other.roots) AS reference
    FROM discovery.selected AS prior
    INNER JOIN discovery.selected AS other USING (bundle)
    CROSS JOIN seeds
    WHERE prior.roots && seeds.refs -- noqa: LT01
)

SELECT DISTINCT reference FROM neighbors WHERE reference IS NOT null
LIMIT $5
