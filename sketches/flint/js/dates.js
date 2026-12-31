// Dates as Flint writes them (util/dates.rs)

import { now } from "../data/mail.js";

const today = new Date(now);
const midnight = (date) => new Date(date.getFullYear(), date.getMonth(), date.getDate());
const daysAgo = (date) => Math.round((midnight(today) - midnight(date)) / 86_400_000);
const daysSinceMonday = (today.getDay() + 6) % 7;

const time = (date) => date.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" }).replace(/\s/g, " ");
const day = (date, format) => date.toLocaleDateString("en-US", format);

/** "9:12 AM" today, then "Tue", "Oct 28", "Sep 2, 2025" */
export function shortDate(text) {
  const date = new Date(text);
  if (daysAgo(date) <= 0) return time(date);
  if (daysAgo(date) <= 6) return day(date, { weekday: "short" });
  if (date.getFullYear() === today.getFullYear()) return day(date, { month: "short", day: "numeric" });
  return day(date, { month: "short", day: "numeric", year: "numeric" });
}

/** "Wed, Nov 4, 2026 at 9:12 AM" */
export const longDate = (text) => `${day(new Date(text), { weekday: "short", month: "short", day: "numeric", year: "numeric" })} at ${time(new Date(text))}`;

/** The section of a list a date falls in */
export function sectionOf(text) {
  const days = daysAgo(new Date(text));
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days <= daysSinceMonday) return "This Week";
  if (days <= daysSinceMonday + 7) return "Last Week";
  return "Older";
}

export const isWithinDays = (text, days) => today - new Date(text) <= days * 86_400_000;
