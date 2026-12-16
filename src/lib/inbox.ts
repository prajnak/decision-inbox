import { addDays, differenceInCalendarDays, format, nextMonday, parseISO, set } from "date-fns"
import type { Item, ItemState } from "./api"

export type View = "open" | "snoozed" | "done" | "filtered"

export const VIEWS: { id: View; label: string; states: ItemState[] }[] = [
  { id: "open", label: "Inbox", states: ["open"] },
  { id: "snoozed", label: "Snoozed", states: ["snoozed"] },
  { id: "done", label: "Done", states: ["done", "dismissed"] },
  { id: "filtered", label: "Filtered out", states: ["filtered"] },
]

export const KIND_LABEL: Record<Item["kind"], string> = {
  decision: "Decision",
  reply: "Reply",
  approval: "Approval",
  review: "Review",
  task: "Task",
  mention: "Mention",
}

export const SOURCE_LABEL: Record<Item["source"], string> = {
  slack: "Slack",
  gmail: "Gmail",
  github: "GitHub",
}

export interface Group {
  label: string
  items: Item[]
}

/** Inbox order: anything with a deadline first, soonest on top, then by kind. */
export function groupInbox(items: Item[]): Group[] {
  const due = items.filter((i) => i.due).sort((a, b) => a.due!.localeCompare(b.due!) || b.ts - a.ts)
  const rest = items.filter((i) => !i.due)
  const of = (kinds: Item["kind"][]) => rest.filter((i) => kinds.includes(i.kind)).sort((a, b) => b.ts - a.ts)
  return [
    { label: "Has a deadline", items: due },
    { label: "Decisions and replies", items: of(["decision", "reply"]) },
    { label: "Approvals", items: of(["approval"]) },
    { label: "Tasks", items: of(["task"]) },
    { label: "Reviews", items: of(["review"]) },
    { label: "Mentions, often a cc", items: of(["mention"]) },
  ].filter((g) => g.items.length > 0)
}

export function dueLabel(due: string, today = new Date()): { text: string; urgent: boolean } {
  const days = differenceInCalendarDays(parseISO(due), today)
  if (days < 0) return { text: "Overdue", urgent: true }
  if (days === 0) return { text: "Due today", urgent: true }
  if (days === 1) return { text: "Due tomorrow", urgent: true }
  return { text: `Due ${format(parseISO(due), "EEE d MMM")}`, urgent: false }
}

const at9 = (d: Date) => set(d, { hours: 9, minutes: 0, seconds: 0, milliseconds: 0 })

export function snoozeChoices(now = new Date()): { label: string; until: Date }[] {
  return [
    { label: "In 3 hours", until: new Date(now.getTime() + 3 * 3600_000) },
    { label: "Tomorrow, 9:00", until: at9(addDays(now, 1)) },
    { label: "Next Monday, 9:00", until: at9(nextMonday(now)) },
  ]
}
