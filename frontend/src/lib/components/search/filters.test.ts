import assert from "node:assert/strict";
import { test } from "node:test";
import { suggestions, valueStep, type Step } from "#/lib/components/search/filter-editor.ts";
import {
  editValue,
  encode,
  label,
  readSchema,
  restore,
  type Field,
  type Filter,
  type Operator,
} from "#/lib/components/search/filters.ts";

const limits = { fields: 32, values: 100, bytes: 4096 };
const is: Operator = { name: "eq", label: "is", arity: "one", suggest: true };
const oneOf: Operator = { name: "il", label: "is one of", arity: "list", suggest: false };
const matches: Operator = { name: "ol", label: "matches", arity: "one", suggest: false, hint: "Use * or ?" };
const missing: Operator = { name: "nl", label: "is missing", arity: "none", suggest: false };
const range: Operator = { name: "bt", label: "between", arity: "pair", suggest: false };
const title: Field = {
  group: "Catalog",
  name: "title",
  label: "Title",
  kind: "text",
  operators: [is, matches, missing],
  options: [],
  restricted: false,
};
const native = { ...title, name: "org.example.title", group: "org.example" };
const count: Field = {
  ...native,
  name: "org.example.episodes",
  label: "Episodes",
  kind: "number",
  operators: [range, oneOf],
};
const fields = [title, native, count];

function choose(step: Step | undefined, value: string) {
  const choices = suggestions(fields, step, value);
  assert.equal(choices.length, 1);
  return choices[0].choose();
}

function next(result: Step | Filter) {
  assert.ok("kind" in result);
  return result;
}

function apply(step: Step | Filter, value: string) {
  const result = choose(next(step), value);
  assert.ok("values" in result);
  return result;
}

test("fields share operator definitions and honor server-supplied budgets", () => {
  const schema = readSchema({
    fields: [title, native].map((item) => ({ ...item, operators: ["eq"] })),
    operators: { eq: is },
    limits: { ...limits, fields: 1 },
  });
  const [left, right] = schema.fields;
  assert.equal(left.operators[0], right.operators[0]);
  const filters = schema.fields.map((field) => apply(valueStep(field, field.operators[0]), "sky"));
  assert.throws(() => encode(filters, "all", schema.limits), /Shorten/);
  assert.equal(restore(encode(filters, "all", limits), schema), null);
});

test("progressive groups support namespace and field lookup without a query language", () => {
  const hints = suggestions(fields, undefined, "");
  assert.deepEqual(
    hints.map((hint) => [hint.label, hint.count]),
    [
      ["Catalog", 1],
      ["org.example", 2],
    ],
  );
  const group = next(hints[1].choose());
  const operator = next(choose(group, "tit"));
  assert.deepEqual(operator, { kind: "operator", field: native });
  assert.deepEqual(choose(undefined, "org.example.tit"), operator);
  const chip = apply(operator, "missing");
  assert.equal(label(chip, fields), "org.example \u00b7 Title is missing");
  assert.deepEqual(chip.values, []);
});

test("ranges keep precision and reject incomplete values", () => {
  const start = next(valueStep(count, range));
  assert.throws(() => choose(start, "12x"), /number/);
  const end = next(choose(start, "0"));
  assert.throws(() => choose(end, "1.2.3"), /number/);
  const chip = apply(end, "9007199254740993");
  assert.deepEqual(chip.values, ["0", "9007199254740993"]);
  assert.equal(label(chip, fields), "Episodes between 0 and 9007199254740993");
});

test("patterns and match mode survive query links with reserved characters", () => {
  const pattern = String.raw`A&B+?%_\*`;
  const chip = apply(valueStep(native, matches), pattern);
  const filters = [chip, apply(valueStep(count, oneOf), "1, 2, 3")];
  const url = new URL("https://example.test/");
  const schema = { fields, limits };
  url.searchParams.set("filter", encode(filters, "any", limits));
  const raw = new URL(url).searchParams.get("filter");
  assert.ok(raw);
  assert.deepEqual(restore(raw, schema), { match: "any", filters });
  assert.equal(editValue(chip), pattern);
  assert.equal(restore(raw, { fields: [title, count], limits }), null);
  assert.equal(restore("not JSON", schema), null);
  assert.equal(restore(encode([chip, chip], "all", limits), schema), null);
  assert.equal(restore(encode([{ ...chip, values: [] }], "all", limits), schema), null);
  assert.equal(encode([], "any", limits), "");
  assert.throws(() => encode([{ ...chip, values: ["é".repeat(2048)] }], "all", limits), /Shorten/);
});

test("list edits preserve literal commas and backslashes", () => {
  const field = { ...native, operators: [oneOf] };
  const step = next(valueStep(field, oneOf));
  const chip = apply(step, String.raw`Action\, comedy, A\\, Drama`);
  assert.deepEqual(chip.values, ["Action, comedy", "A\\", "Drama"]);
  assert.deepEqual(apply(step, editValue(chip)), chip);
  assert.throws(() => choose(step, "TV,,Movie"), /Enter a value/);
});

test("mapping operator choices show descriptions but submit native values", () => {
  const field: Field = {
    ...title,
    name: "operator",
    label: "Mapping operator",
    restricted: true,
    options: [
      ["<=>", "Bidirectional match"],
      ["=>", "Left-to-right match"],
    ],
  };
  const chip = apply(valueStep(field, is), "bidirectional");
  assert.deepEqual(chip.values, ["<=>"]);
  assert.equal(label(chip, [field]), "Mapping operator is Bidirectional match");
  assert.equal(editValue(chip), "Bidirectional match");
  const step = next(valueStep(field, oneOf));
  assert.deepEqual(apply(step, "Bidirectional match, =>").values, ["<=>", "=>"]);
  assert.throws(() => choose(step, "invalid"), /Choose from/);
});
