WITH eligible AS MATERIALIZED (
    SELECT
        item.source,
        item.key,
        item.reference,
        item.media_class,
        item.first_date,
        item.shape = 'run' AS serial,
        CASE
            WHEN
                item.shape = 'single'
                OR (item.shape = 'run' AND units.single)
                THEN 'whole'
            ELSE item.shape
        END AS form
    FROM scoped_item AS item
    LEFT JOIN (
        SELECT
            target.source,
            target.key,
            bool_and(target.count = 1) AS single
        FROM scoped_target AS target
        WHERE target.shape = 'run' AND target.comparable
        GROUP BY target.source, target.key
    ) AS units ON item.source = units.source AND item.key = units.key
    WHERE item.parent IS null
),

titled AS (
    SELECT DISTINCT
        a.source AS left_source,
        a.key AS left_key,
        b.source AS right_source,
        b.key AS right_key
    FROM scoped_title AS a
    INNER JOIN scoped_title AS b
        ON
            a.normalized = b.normalized
            AND a.media_class = b.media_class
            AND a.source < b.source
    WHERE length(a.normalized) >= 3
)

SELECT
    l.reference AS left_ref,
    r.reference AS right_ref,
    ARRAY['title', 'first_release'] AS fields,
    CASE
        WHEN abs(l.first_date - r.first_date) <= 2 THEN 'commit'
        ELSE 'propose'
    END AS tier
FROM titled
INNER JOIN eligible AS l
    ON titled.left_source = l.source AND titled.left_key = l.key
INNER JOIN eligible AS r
    ON titled.right_source = r.source AND titled.right_key = r.key
WHERE
    abs(l.first_date - r.first_date) <= 60
    AND (
        (l.form = r.form)
        OR (l.serial AND r.form = 'container')
        OR (r.serial AND l.form = 'container')
    )
