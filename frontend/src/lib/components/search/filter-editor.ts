import type { Field, Operator, Filter } from "$/lib/components/search/filters";
import type { FilterHint, FilterStep } from "@trakkin/svelte";

export type Step = FilterStep<Field>;
type ValueStep = Extract<Step, { kind: "value" }>;
type Hint = FilterHint<Field>;

function splitList(input: string) {
  const values = [""];
  for (let i = 0; i < input.length; i++) {
    if (input[i] === ",") {
      values.push("");
      continue;
    }
    if (input[i] === "\\" && ["\\", ","].includes(input[i + 1])) i++;
    values[values.length - 1] += input[i];
  }
  return values.map((value) => value.trim());
}

function parseValue(field: Field, input: string) {
  const text = input.trim();
  if (!text || text.includes("\0")) throw new Error("Enter a value.");
  if (!field.restricted) return input;
  const option = field.options.find(([value, label]) => text === value || text.toLowerCase() === label.toLowerCase());
  if (!option) throw new Error(choiceHint(field));
  return option[0];
}

function choiceHint(field: Field) {
  return `Choose from ${field.options.map(([, label]) => label).join(", ")}.`;
}

export function valueStep(field: Field, operator: Operator): Step | Filter {
  if (operator.arity === "none") return { field, operator, values: [] };
  return { kind: "value", field, operator };
}

export function prompt(step: Step) {
  if (step.kind === "fields") return "Find a field\u2026";
  if (step.kind === "operator") return "Choose an operator\u2026";
  return step.operator.arity === "list" ? "Comma-separated values" : "Value";
}

export function helpText(step?: Step) {
  if (step?.kind !== "value") return "";
  const choices = step.operator.arity === "list" && step.field.restricted ? choiceHint(step.field) : "";
  return [step.operator.hint, choices].filter(Boolean).join(" ");
}

function valueHints(step: ValueStep, input: string, matches: (value: string) => boolean) {
  const { field, operator } = step;
  const options: Hint[] = operator.suggest
    ? field.options
        .filter(([value, name]) => matches(value) || matches(name))
        .map(([value, name]) => ({
          label: name,
          detail: name === value ? "" : value,
          choose: () => ({ field, operator, values: [value] }),
        }))
    : [];
  if (operator.suggest && field.restricted) return options;
  if (!input.trim() || options.some((item) => item.label === input)) return options;
  options.unshift({
    label: input,
    detail: "Apply",
    choose() {
      if (operator.arity === "list") {
        const values = splitList(input).map((value) => parseValue(field, value));
        return { field, operator, values };
      }
      return { field, operator, values: [parseValue(field, input)] };
    },
  });
  return options;
}

function groupHints(fields: Field[]): Hint[] {
  const groups = Map.groupBy(fields, (field) => field.group);
  return Array.from(groups, ([group, items]) => ({
    group,
    label: group,
    detail: items
      .slice(0, 2)
      .map((item) => item.label)
      .join(", "),
    count: items.length,
    choose: () => ({ kind: "fields", group }),
  }));
}

export function suggestions(fields: Field[], step: Step | undefined, input: string): Hint[] {
  const needle = input.trim().toLowerCase();
  const matches = (value: string) => value.toLowerCase().includes(needle);
  if (step?.kind === "value") return valueHints(step, input, matches);
  if (step?.kind === "operator") {
    return step.field.operators
      .filter((op) => matches(op.label))
      .map((op) => ({
        label: op.label,
        detail: op.hint ?? undefined,
        choose: () => valueStep(step.field, op),
      }));
  }
  if (!needle && !step?.group) return groupHints(fields);
  return fields
    .filter((field) => (!step?.group || step.group === field.group) && (matches(field.label) || matches(field.name)))
    .map((field) => ({
      group: field.group,
      label: field.label,
      detail: step?.group ? undefined : field.group,
      choose: () => ({ kind: "operator", field }),
    }));
}
