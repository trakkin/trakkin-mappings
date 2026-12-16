SELECT
    link.reference AS bucket,
    item.reference AS left_ref,
    link.reference AS right_ref,
    ARRAY[link.field] AS fields,
    'commit' AS tier
FROM scoped_item AS item
INNER JOIN scoped_link AS link
    ON item.source = link.source AND item.key = link.key
INNER JOIN scoped_item AS cited ON link.reference = cited.reference
WHERE item.media_class = cited.media_class

UNION ALL

SELECT
    left_link.reference AS bucket,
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
LEFT JOIN scoped_item AS cited ON left_link.reference = cited.reference
WHERE a.media_class = b.media_class AND cited.reference IS null
