import type { EntryDetails, Place, View } from "#/lib/api/generated/client.ts";
import { formatDate } from "#/lib/format.ts";

type Link = {
  to: string;
  via: string | null;
  mappings: string[];
  places: Place[];
  title: string | null;
  date: string | null;
};

export type Node = {
  label: string;
  name: string;
  dimension: string;
  value: string;
  unit: string;
  target: string | null;
  regular: boolean;
  date: string | null;
  path: [string, string][];
  children: Node[];
  links: Map<string, Link[]>;
};

export type Covered = [mapped: number, total: number];

export type Line = Pick<Link, "to" | "via" | "mappings" | "title"> & { here: string; there: string };

export type Group = { source: string; lines: Line[]; covered?: Covered };

const itself = "The entry itself";
const separator = " \u00b7 ";

export function sourceOf(reference: string) {
  return reference.slice(0, reference.indexOf("://"));
}

export function outline({ entry, parts, part_connections }: EntryDetails): Node {
  const own = parts.map(() => new Map<string, Link[]>());
  for (const { first, count, places, ...link } of part_connections) {
    const source = sourceOf(link.to);
    for (let i = 0; i < count; i++) {
      const links = own[first + i];
      const reached = count > 1 ? [onward(places[0], i)] : places;
      links.set(source, [...(links.get(source) ?? []), { ...link, places: reached }]);
    }
  }
  const root: Node = {
    label: entry.title || entry.reference,
    name: entry.title || entry.reference,
    dimension: "",
    value: "",
    unit: "",
    target: null,
    regular: false,
    date: null,
    path: [],
    children: [],
    links: new Map(),
  };
  const nodes: Node[] = [];
  for (const [index, { parent, title, ...part }] of parts.entries()) {
    const above = parent === null ? root : nodes[parent];
    const node = {
      ...part,
      name: title ?? part.label,
      path: [...above.path, [part.dimension, part.value]] satisfies Node["path"],
      children: [],
      links: new Map([...above.links, ...own[index]]),
    };
    above.children.push(node);
    nodes.push(node);
  }
  return root;
}

function onward(place: Place, steps: number): Place {
  const position = String(Number(place.first) + steps);
  return { ...place, first: position, last: position };
}

export function leaves(node: Node): Node[] {
  return node.children.length ? node.children.flatMap(leaves) : [node];
}

export function leavesWithin(node: Node, above: string[] = []): { node: Node; above: string[] }[] {
  return node.children.flatMap((child) =>
    child.children.length ? leavesWithin(child, [...above, child.label]) : { node: child, above },
  );
}

/** Follows labels joined by slashes, which can contain slashes themselves. */
export function follow(node: Node, path: string): Node[] {
  const next = node.children.find(({ label }) => path === label || path.startsWith(`${label}/`));
  return next ? [next, ...follow(next, path.slice(next.label.length + 1))] : [];
}

export function kindOf({ dimension }: Node) {
  const name = dimension.replaceAll("_", " ");
  return name.charAt(0).toUpperCase() + name.slice(1);
}

export function period(node: Node) {
  if (!node.children.length) return node.date ? formatDate(node.date) : "";
  const years = leaves(node)
    .flatMap(({ date }) => date?.slice(0, 4) ?? [])
    .toSorted();
  return years.length ? range(years[0], years.at(-1)!) : "";
}

export function covered(node: Node, source: string): Covered {
  const all = leaves(node);
  return [all.filter(({ links }) => links.has(source)).length, all.length];
}

export function sourcesWithin(node: Node) {
  return [...new Set(leaves(node).flatMap(({ links }) => [...links.keys()]))].toSorted();
}

export function matches(node: Node, source: string, above: string[] = []): Line[] {
  const hits = leaves(node).flatMap((leaf) => (leaf.links.get(source) ?? []).map((link) => ({ leaf, link })));
  return Array.from(
    Map.groupBy(hits, ({ link }) => link.to),
    ([to, found]) => ({
      to,
      via: found[0].link.via,
      mappings: [...new Set(found.flatMap(({ link }) => link.mappings))],
      title: found.length === 1 ? found[0].link.title : null,
      here: positions(node, new Set(found.map(({ leaf }) => leaf)), above).join(", ") || above.join(separator),
      there: written([...new Set(found.map(({ link }) => link.places))].flat()),
    }),
  );
}

export function groupLines(node: Node, above: string[] = []): Group[] {
  return sourcesWithin(node).map((source) => ({
    source,
    lines: matches(node, source, above),
    covered: covered(node, source),
  }));
}

export function entryGroups({ connections }: EntryDetails, root: Node): Group[] {
  const inside = root.children.length ? sourcesWithin(root).flatMap((source) => matches(root, source)) : [];
  const lines = connections.map(({ to, via, mappings, here, there }): Line => {
    const within = inside.find((line) => line.to === to);
    const places = within && !here.length ? within : { here: written(here), there: written(there) };
    return {
      to,
      via,
      title: null,
      mappings: [...new Set([...mappings, ...(within?.mappings ?? [])])],
      here: places.here,
      there: places.there,
    };
  });
  lines.push(...inside.filter((line) => !lines.some(({ to }) => to === line.to)));
  return Array.from(
    Map.groupBy(lines, ({ to }) => sourceOf(to)),
    ([source, found]) => ({ source, lines: found }),
  ).toSorted((a, b) => (a.source < b.source ? -1 : 1));
}

export function written(places: Place[]) {
  if (!places.length) return itself;
  return Array.from(
    Map.groupBy(places, ({ within, unit }) => within + separator + unit),
    (group) => {
      const [{ within, unit }] = group[1];
      const spans: { first: string; last: string | null }[] = [];
      for (const { first, last } of group[1].toSorted((a, b) => Number(a.first) - Number(b.first))) {
        const previous = spans.at(-1);
        if (previous?.last && Number(previous.last) + 1 === Number(first)) previous.last = last;
        else if (previous?.first !== first) spans.push({ first, last });
      }
      const shown = spans.map(({ first, last }) => (last === null ? `${first}+` : range(first, last))).join(", ");
      return [within, unit ? `${unit} ${shown}` : shown].filter(Boolean).join(separator);
    },
  ).join(", ");
}

function range(first: string, last: string) {
  return first === last ? first : `${first}\u2013${last}`;
}

/** Groups the positions that nothing at a source is connected to by the parts around them. */
export function leftOver(root: Node, source: string) {
  const open = leavesWithin(root).filter(({ node }) => node.regular && !node.links.has(source));
  return Array.from(
    Map.groupBy(open, ({ above }) => above.join(separator)),
    ([within, found]) => ({ within, nodes: found.map(({ node }) => node) }),
  );
}

function isNamed({ label, value }: Node) {
  return !label.endsWith(` ${value}`);
}

function positions(node: Node, chosen: Set<Node>, above: string[]): string[] {
  const found: string[] = [];
  let runs: Node[][] = [];
  let previous: Node | undefined;
  const finish = () => {
    if (runs.length) found.push([...above, runs.map(span).join(", ")].join(separator));
    runs = [];
  };
  for (const child of node.children) {
    if (leaves(child).every((leaf) => chosen.has(leaf))) {
      if (previous && !isNamed(previous) && !isNamed(child) && previous.dimension === child.dimension)
        runs.at(-1)!.push(child);
      else runs.push([child]);
      previous = child;
      continue;
    }
    previous = undefined;
    const inside = positions(child, chosen, [...above, child.label]);
    if (inside.length) finish();
    found.push(...inside);
  }
  finish();
  return found;
}

function span(run: Node[]) {
  const [first, last] = [run[0], run.at(-1)!];
  return isNamed(first) ? first.label : [first.unit, range(first.value, last.value)].filter(Boolean).join(" ");
}

/** Writes parts as one side of a mapping statement. */
export function select(reference: string, view: View | undefined, nodes: Node[]) {
  const root = quoted(reference, /^[^\s,()[\]{}<>!#"@]+$/);
  const groups = Map.groupBy(nodes.flatMap(selectable), ({ target, path }) =>
    JSON.stringify([target, path.slice(0, -1)]),
  );
  const selections = Array.from(groups.values(), (parts) => {
    const [{ target, path, dimension }] = parts;
    if (!target) return root;
    const fields = [
      ...path.slice(0, -1).map(([name, value]) => `${name}=${scalar(value)}`),
      `${dimension}=${values(parts.map(({ value }) => value))}`,
      ...Object.entries(view?.at ?? {}).map(([name, value]) => `${name}=${scalar(value)}`),
    ];
    return `${root} :: ${target}(${fields.join(", ")})`;
  });
  return selections.length > 1 ? `[${selections.join(", ")}]` : (selections[0] ?? root);
}

function selectable(node: Node): Node[] {
  return node.target || !node.children.length ? [node] : node.children.flatMap(selectable);
}

function values(all: string[]) {
  if (all.length === 1) return scalar(all[0]);
  const consecutive = all.every((value, i) => /^\d+$/.test(value) && Number(value) === Number(all[0]) + i);
  return consecutive ? `${all[0]}..${all.at(-1)}` : `{${all.map(scalar).join(", ")}}`;
}

function scalar(value: string) {
  return quoted(value, /^[\w:+%/-]+(\.[\w:+%/-]+)*$/);
}

function quoted(text: string, plain: RegExp) {
  return plain.test(text) ? text : JSON.stringify(text);
}
