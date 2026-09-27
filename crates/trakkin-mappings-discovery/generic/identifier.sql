SELECT
    a.reference AS left_ref,
    b.reference AS right_ref,
    ARRAY[split_part(left_link.reference, '://', 1)] AS fields,
    'commit' AS tier
FROM scoped_link AS left_link
INNER JOIN scoped_link AS right_link
    ON
        left_link.reference = right_link.reference
        AND left_link.source < right_link.source
INNER JOIN scoped_item AS a
    ON left_link.source = a.source AND left_link.key = a.key
INNER JOIN scoped_item AS b
    ON right_link.source = b.source AND right_link.key = b.key
WHERE a.media_class = b.media_class
