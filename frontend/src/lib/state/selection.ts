export function withItem<T>(items: T[] = [], item: T, included: boolean) {
  return included ? [...items, item] : items.filter((other) => other !== item);
}
