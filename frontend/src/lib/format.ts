const dates = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeZone: "UTC" });
const times = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function formatDate(date: string) {
  return /^\d{4}-\d{2}-\d{2}/.test(date) ? dates.format(new Date(date)) : date;
}

export function formatTime(time: string) {
  return times.format(new Date(time));
}
