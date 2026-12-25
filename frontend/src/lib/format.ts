const dates = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeZone: "UTC" });
const times = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function countLabel(count: number, noun: string, plural = `${noun}s`) {
  return `${count.toLocaleString()} ${count === 1 ? noun : plural}`;
}

export function joined(...parts: unknown[]) {
  return parts.filter(Boolean).join(" \u00b7 ");
}

export function formatDate(date: string) {
  return /^\d{4}-\d{2}-\d{2}/.test(date) ? dates.format(new Date(date)) : date;
}

export function formatTime(time: string) {
  return times.format(new Date(time));
}
