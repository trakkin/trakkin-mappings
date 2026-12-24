const dates = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeZone: "UTC" });

export function formatDate(date: string) {
  return /^\d{4}-\d{2}-\d{2}/.test(date) ? dates.format(new Date(date)) : date;
}
