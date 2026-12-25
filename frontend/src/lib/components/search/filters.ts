import type { SearchFilter } from "@trakkin/svelte";
import type { Description, Field as FilterField, Limits, SearchHints } from "#/lib/api/generated/client.ts";

export type Operator = Description & { name: string };
export type Field = Omit<FilterField, "operators"> & { operators: Operator[] };
export type Filter = SearchFilter<Field>;
export type Mode = "all" | "any";

export function readSchema({ fields, operators, limits }: SearchHints) {
  const definitions = Object.fromEntries(Object.entries(operators).map(([name, op]) => [name, { name, ...op }]));
  return {
    fields: fields.map((field) => ({ ...field, operators: field.operators.map((name) => definitions[name]) })),
    limits,
  };
}

function withinLimits(raw: string, filters: Pick<Filter, "values">[], limits: Limits) {
  return (
    filters.length <= limits.fields &&
    filters.reduce((count, filter) => count + filter.values.length, 0) <= limits.values &&
    new TextEncoder().encode(raw).length <= limits.bytes
  );
}

export function restore(
  raw: string,
  { fields, limits }: ReturnType<typeof readSchema>,
): { match: Mode; filters: Filter[] } | null {
  if (!raw) return { match: "all", filters: [] };
  try {
    const state = JSON.parse(raw);
    if (!["all", "any"].includes(state.match) || !state.filters.length || !withinLimits(raw, state.filters, limits))
      return null;
    const seen = new Set();
    const filters = [];
    for (const { field: name, op, values } of state.filters) {
      const field = fields.find((item) => item.name === name);
      const operator = field?.operators.find((item) => item.name === op);
      if (!field || !operator || seen.has(field) || !Array.isArray(values)) return null;
      const count = { none: 0, one: 1, pair: 2, list: 0 }[operator.arity];
      if (operator.arity === "list" ? !values.length : values.length !== count) return null;
      if (values.some((value: unknown) => typeof value !== "string" || !value.trim())) return null;
      seen.add(field);
      filters.push({ field, operator, values });
    }
    return { match: state.match, filters };
  } catch {
    return null;
  }
}

/** Writes a search with one filter. */
export function filterBy(field: string, op: string, ...values: string[]) {
  return JSON.stringify({ match: "all", filters: [{ field, op, values }] });
}

export function encode(filters: Filter[], mode: Mode, limits: Limits) {
  if (!filters.length) return "";
  const raw = JSON.stringify({
    match: filters.length > 1 ? mode : "all",
    filters: filters.map(({ field, operator, values }) => ({ field: field.name, op: operator.name, values })),
  });
  if (!withinLimits(raw, filters, limits)) throw new Error("Shorten your filters or remove some values.");
  return raw;
}

function displayValue(field: Field, value: string) {
  return field.options.find(([key]) => key === value)?.[1] ?? value;
}

export function label({ field, operator, values }: Filter, fields: Field[]) {
  const ambiguous = fields.some((other) => other !== field && other.label === field.label);
  const name = ambiguous ? `${field.group} \u00b7 ${field.label}` : field.label;
  const prefix = `${name} ${operator.label}`;
  if (!values.length) return prefix;
  const names = values.map((value) => displayValue(field, value));
  if (operator.arity !== "list") return `${prefix} ${names.join(" and ")}`;
  return `${prefix} ${names.map((text) => (text.includes(",") ? `"${text}"` : text)).join(", ")}`;
}

export function editValue({ field, operator, values }: Filter) {
  if (operator.arity === "list")
    return values.map((value) => displayValue(field, value).replace(/[\\,]/g, "\\$&")).join(", ");
  return operator.suggest ? displayValue(field, values[0]) : (values[0] ?? "");
}
