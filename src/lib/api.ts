import { invoke } from "@tauri-apps/api/core"

export type ItemState = "open" | "snoozed" | "done" | "dismissed" | "filtered"
export type Source = "slack" | "gmail" | "github"

export interface Item {
  id: string
  source: Source
  kind: "reply" | "decision" | "review" | "approval" | "task" | "mention"
  who: string
  title: string
  detail: string
  url: string
  ts: number
  due: string | null
  suggestion: string | null
  sensitive: boolean
  state: ItemState
  snooze_until: number | null
  filter_reason: string | null
}

export interface SourceReport {
  source: Source
  fetched: number
  kept: number
  filtered: number
  error: string | null
}

export interface Meta {
  data_dir: string
  rules_file: string
  custom_rules: boolean
  snapshot_file: string
  slack_snapshot_at: string | null
  last_refresh: number | null
  tools: [string, string | null][]
}

export const api = {
  list: () => invoke<Item[]>("list_items"),
  meta: () => invoke<Meta>("meta"),
  refresh: () => invoke<SourceReport[]>("refresh"),
  setState: (id: string, to: Exclude<ItemState, "filtered">, snoozeUntil?: number) =>
    invoke<void>("set_state", { id, to, snoozeUntil: snoozeUntil ?? null }),
}
