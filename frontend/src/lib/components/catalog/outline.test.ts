import assert from "node:assert/strict";
import { test } from "node:test";
import { entryItself } from "@trakkin/mapping-editor/reference";
import type { Entry, EntryDetails, Part, PartConnection, Place } from "#/lib/api/generated/client.ts";
import {
  covered,
  entryGroups,
  follow,
  leaves,
  leftOver,
  matches,
  outline,
  select,
  written,
} from "#/lib/components/catalog/outline.ts";

const entry = (reference: string) => ({ reference, title: reference }) as Entry;
const place = (first: string, last: string | null, within = "", unit = ""): Place => ({ within, unit, first, last });

function part(dimension: string, value: string, parent: number | null = null, more: Partial<Part> = {}): Part {
  const kind = dimension.charAt(0).toUpperCase() + dimension.slice(1);
  return {
    dimension,
    kind,
    value,
    parent,
    label: `${kind} ${value}`,
    named: false,
    unit: "",
    target: dimension,
    regular: true,
    title: null,
    date: null,
    ...more,
  };
}

function connect(first: number, count: number, to: string, places: Place[], more: Partial<PartConnection> = {}) {
  return { first, count, to, places, via: null, mappings: [`${to} ${first}`], title: null, ...more };
}

function details(parts: Part[], part_connections: PartConnection[], connections: EntryDetails["connections"] = []) {
  return { entry: entry("left://1"), parts, part_connections, connections } as EntryDetails;
}

const season = { unit: "Season" };
const show = details(
  [
    part("season", "1", null, season),
    part("episode", "1", 0),
    part("episode", "2", 0),
    part("episode", "3", 0),
    part("season", "2", null, season),
    part("episode", "1", 4),
    part("episode", "2", 4),
    part("season", "0", null, { ...season, label: "Specials", named: true }),
    part("episode", "1", 7, { title: "Recap", regular: false }),
  ],
  [
    connect(0, 1, "right://whole", []),
    connect(1, 2, "right://split", [place("11", "12")]),
    connect(5, 2, "right://split", [place("1", "2", "Part 2")]),
    connect(8, 1, "other://film", []),
  ],
);

test("a part follows its own mappings before those of the part around it", () => {
  const root = outline(show);
  assert.deepEqual(
    matches(root, "right").map(({ to, here, there, mappings }) => ({ to, here, there, mappings: mappings.length })),
    [
      { to: "right://split", here: "Season 1 \u00b7 1–2, Season 2", there: "11–12, Part 2 \u00b7 1–2", mappings: 2 },
      { to: "right://whole", here: "Season 1 \u00b7 3", there: entryItself, mappings: 1 },
    ],
  );
  assert.deepEqual(covered(root, "right"), [5, 6]);
  assert.deepEqual(covered(root, "other"), [1, 6]);
  assert.deepEqual(matches(follow(root, "Season 2/Episode 2")[1], "right"), [
    {
      to: "right://split",
      via: null,
      mappings: ["right://split 5"],
      title: null,
      here: "",
      there: "Part 2 \u00b7 2",
    },
  ]);
});

test("positions are left over until something at the source is connected to them", () => {
  const left = (source: string) =>
    leftOver(outline(show), source).map(({ within, nodes }) => [within, nodes.map(({ value }) => value)]);
  assert.deepEqual(left("right"), []);
  assert.deepEqual(left("other"), [
    ["Season 1", ["1", "2", "3"]],
    ["Season 2", ["1", "2"]],
  ]);
});

test("mappings of the entry itself come first and show the parts that are mapped as well", () => {
  const same = (to: string) => ({ to, via: null, mappings: ["same"], here: [], there: [] });
  const groups = entryGroups({ ...show, connections: [same("right://split"), same("right://2")] }, outline(show));
  assert.deepEqual(
    groups.map(({ source, lines }) => [source, lines.map(({ to, here, mappings }) => [to, here, mappings.length])]),
    [
      ["other", [["other://film", "Specials", 1]]],
      [
        "right",
        [
          ["right://split", "Season 1 \u00b7 1–2, Season 2", 3],
          ["right://2", entryItself, 1],
          ["right://whole", "Season 1 \u00b7 3", 1],
        ],
      ],
    ],
  );
});

test("parts at uneven depths keep their own names", () => {
  const book = details(
    [
      part("book", "1", null, { unit: "Book" }),
      part("part", "1", 0, { unit: "Part" }),
      part("chapter", "1", 1, { unit: "Chapter" }),
      part("chapter", "2", 1, { unit: "Chapter" }),
      part("chapter", "3", 0, { unit: "Chapter" }),
      part("note", "end", null, { unit: "Note", label: "Afterword", named: true }),
    ],
    [connect(3, 3, "right://1", [place("1", "3")])],
  );
  const root = outline(book);
  assert.equal(leaves(root).length, 4);
  assert.equal(
    matches(root, "right")[0].here,
    "Book 1 \u00b7 Part 1 \u00b7 Chapter 2, Book 1 \u00b7 Chapter 3, Afterword",
  );
});

test("positions join neighbors and keep other places apart", () => {
  assert.equal(written([place("4", "6"), place("1", "3"), place("9", "9")]), "1–6, 9");
  assert.equal(written([place("5", null, "Season 2", "Episode")]), "Season 2 \u00b7 Episode 5+");
  assert.equal(written([place("Specials", "Specials"), place("2", "2", "Season 1")]), "Specials, Season 1 \u00b7 2");
});

test("chosen parts become one side of a mapping", () => {
  const root = outline(show);
  const view = { key: "official", label: "Official order", at: { order: "official" } };
  const [first, second, specials] = root.children;
  assert.equal(select("left://1", view, first.children), "left://1 :: episode(season=1, episode=1..3, order=official)");
  assert.equal(
    select("left://1", undefined, [first.children[0], first.children[2]]),
    "left://1 :: episode(season=1, episode={1, 3})",
  );
  assert.equal(select("left://1", undefined, [first, second]), "left://1 :: season(season=1..2)");
  assert.equal(
    select("left://1", undefined, [first.children[2], second.children[0]]),
    "[left://1 :: episode(season=1, episode=3), left://1 :: episode(season=2, episode=1)]",
  );
  assert.equal(
    select("left://1", undefined, [{ ...specials, target: null }]),
    "left://1 :: episode(season=0, episode=1)",
  );
  assert.equal(select("left://a (b)", undefined, []), '"left://a (b)"');
});
