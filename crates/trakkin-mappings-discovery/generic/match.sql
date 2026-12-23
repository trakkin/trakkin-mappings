WITH dateable AS (
    SELECT array(
        SELECT jsonb_array_elements_text(
            current_setting('trakkin.date_match_tags')::jsonb
        )
    ) AS tags
),

identified AS MATERIALIZED (
    SELECT
        link.source,
        link.key,
        split_part(link.reference, '://', 1) AS other
    FROM scoped_link AS link
    UNION
    SELECT
        cited.source,
        cited.key,
        link.source AS other
    FROM scoped_link AS link
    INNER JOIN scoped_item AS cited ON link.reference = cited.reference
    UNION
    SELECT
        left_link.source,
        left_link.key,
        right_link.source AS other
    FROM scoped_link AS left_link
    INNER JOIN scoped_link AS right_link
        ON
            left_link.reference = right_link.reference
            AND left_link.source <> right_link.source
),

eligible AS MATERIALIZED (
    SELECT
        item.source,
        item.key,
        item.reference,
        item.media_class,
        CASE
            WHEN jsonb_typeof(item.facts -> 'tags') = 'array'
                THEN array(
                    SELECT jsonb_array_elements_text(item.facts -> 'tags')
                )
        END AS tags,
        item.first_date,
        item.last_date,
        coalesce(known.namespaces, '{}') AS identified,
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
    LEFT JOIN (
        SELECT
            identified.source,
            identified.key,
            array_agg(identified.other) AS namespaces
        FROM identified
        GROUP BY identified.source, identified.key
    ) AS known ON item.source = known.source AND item.key = known.key
    WHERE item.parent IS null
),

title_items AS (
    SELECT
        title.normalized,
        title.media_class,
        title.source,
        title.key,
        bool_or(title.kind = 'native') AS native,
        count(*) OVER (
            PARTITION BY title.normalized, title.media_class, title.source
        ) AS source_count
    FROM scoped_title AS title
    WHERE length(title.normalized) >= 3
    GROUP BY title.normalized, title.media_class, title.source, title.key
),

common AS MATERIALIZED (
    SELECT normalized, media_class, source, key, native, crowd
    FROM (
        SELECT
            title_items.*,
            max(source_count) OVER shared AS crowd,
            count(*) OVER shared AS total
        FROM title_items
        WINDOW shared AS (PARTITION BY normalized, media_class)
    ) AS titles
    WHERE total > crowd AND total <= 16
),

titled AS (
    SELECT
        left_title.source AS left_source,
        left_title.key AS left_key,
        right_title.source AS right_source,
        right_title.key AS right_key,
        bool_or(left_title.native AND right_title.native) AS native,
        true AS equal,
        false AS prefix,
        min(left_title.crowd) AS crowd
    FROM common AS left_title
    INNER JOIN common AS right_title
        ON
            left_title.normalized = right_title.normalized
            AND left_title.media_class = right_title.media_class
            AND left_title.source < right_title.source
    GROUP BY
        left_title.source,
        left_title.key,
        right_title.source,
        right_title.key
),

dated AS (
    SELECT
        a.source AS left_source,
        a.key AS left_key,
        b.source AS right_source,
        b.key AS right_key,
        false AS native,
        false AS equal,
        false AS prefix,
        null::bigint AS crowd
    FROM eligible AS a
    CROSS JOIN dateable
    CROSS JOIN (VALUES (-2), (-1), (0), (1), (2)) AS shift (days)
    INNER JOIN eligible AS b
        ON
            b.first_date = a.first_date + shift.days
            AND b.media_class = a.media_class
            AND a.source < b.source
    WHERE
        a.tags && dateable.tags
        AND b.tags && dateable.tags
        AND a.tags && b.tags
        AND NOT b.source = any(a.identified)
        AND NOT a.source = any(b.identified)
        AND (
            (a.form = 'whole' AND b.form = 'whole' AND abs(shift.days) <= 1)
            OR (a.form = 'run' AND b.form = 'run')
            OR (a.serial AND b.form = 'container')
            OR (b.serial AND a.form = 'container')
        )
),

container_title AS MATERIALIZED (
    SELECT DISTINCT
        title.source,
        title.key,
        title.normalized
    FROM eligible AS container
    INNER JOIN scoped_title AS title
        ON container.source = title.source AND container.key = title.key
    WHERE
        container.form = 'container'
        AND cardinality(container.tags) > 0
        AND length(title.normalized) >= 4
),

prefixed AS (
    SELECT DISTINCT
        container_title.source AS container_source,
        container_title.key AS container_key,
        entry.source AS entry_source,
        entry.key AS entry_key
    FROM container_title
    INNER JOIN scoped_title AS entry
        ON
            entry.source <> container_title.source
            AND entry.normalized > container_title.normalized
            AND entry.normalized < container_title.normalized || chr(1114111)
),

prefix AS (
    SELECT
        ordered.left_source,
        ordered.left_key,
        ordered.right_source,
        ordered.right_key,
        false AS native,
        false AS equal,
        true AS prefix,
        null::bigint AS crowd
    FROM prefixed
    CROSS JOIN LATERAL (
        SELECT
            least(
                prefixed.container_source, prefixed.entry_source
            ) AS left_source,
            CASE
                WHEN prefixed.container_source < prefixed.entry_source
                    THEN prefixed.container_key
                ELSE prefixed.entry_key
            END AS left_key,
            greatest(prefixed.container_source, prefixed.entry_source)
                AS right_source,
            CASE
                WHEN prefixed.container_source < prefixed.entry_source
                    THEN prefixed.entry_key
                ELSE prefixed.container_key
            END AS right_key
    ) AS ordered
),

candidates AS (
    SELECT
        found.left_source,
        found.left_key,
        found.right_source,
        found.right_key,
        bool_or(found.native) AS native,
        bool_or(found.equal) AS equal,
        bool_or(found.prefix) AS prefix,
        min(found.crowd) AS crowd
    FROM (
        SELECT * FROM titled
        UNION ALL
        SELECT * FROM dated
        UNION ALL
        SELECT * FROM prefix
    ) AS found
    GROUP BY
        found.left_source,
        found.left_key,
        found.right_source,
        found.right_key
)

SELECT
    l.reference AS left_ref,
    r.reference AS right_ref,
    CASE
        WHEN candidates.native THEN ARRAY['native_title']
        WHEN candidates.equal THEN ARRAY['title']
        WHEN candidates.prefix THEN ARRAY['title_prefix']
        ELSE ARRAY['similar_title']
    END
    || CASE
        WHEN abs(l.first_date - r.first_date) <= 2 THEN ARRAY['first_release']
        ELSE ARRAY[]::text[]
    END AS fields,
    jsonb_build_object(
        'prefix', candidates.prefix::integer,
        'unique', coalesce(1.0 / candidates.crowd, 0),
        'near', coalesce(7.0 / (7 + abs(l.first_date - r.first_date)), 0),
        'within',
        CASE
            WHEN l.form = 'container' AND r.serial
                THEN coalesce((
                    r.first_date
                    BETWEEN l.first_date - 3
                    AND coalesce(
                        l.last_date, current_setting('trakkin.as_of')::date
                    )
                    + 3
                )::integer, 0)
            WHEN r.form = 'container' AND l.serial
                THEN coalesce((
                    l.first_date
                    BETWEEN r.first_date - 3
                    AND coalesce(
                        r.last_date, current_setting('trakkin.as_of')::date
                    )
                    + 3
                )::integer, 0)
            ELSE 0
        END,
        'tags',
        CASE
            WHEN l.tags && r.tags THEN 1
            WHEN l.tags IS null OR r.tags IS null THEN 0
            WHEN cardinality(l.tags) + cardinality(r.tags) = 0 THEN 0
            ELSE -1
        END
    ) AS features
FROM candidates
INNER JOIN eligible AS l
    ON candidates.left_source = l.source AND candidates.left_key = l.key
INNER JOIN eligible AS r
    ON candidates.right_source = r.source AND candidates.right_key = r.key
WHERE
    l.media_class = r.media_class
    AND (candidates.equal OR l.tags && r.tags)
    AND (
        (l.form = 'whole' AND r.form = 'whole')
        OR (l.form = 'run' AND r.form = 'run')
        OR (l.serial AND r.form = 'container')
        OR (r.serial AND l.form = 'container')
        OR (
            l.form = 'container'
            AND r.form = 'container'
            AND candidates.equal
        )
    )
    AND NOT r.source = any(l.identified)
    AND NOT l.source = any(r.identified)
