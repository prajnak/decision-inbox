import { useEffect, useMemo, useRef, useState } from "react"
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import { useHotkeys } from "react-hotkeys-hook"
import { openUrl } from "@tauri-apps/plugin-opener"
import { formatDistanceToNowStrict, parseISO } from "date-fns"
import { toast } from "sonner"
import {
  AlarmClock, Check, ExternalLink, GitPullRequest, Inbox, ListFilter, Lock, Mail,
  MessageSquare, RefreshCw, Undo2, X,
} from "lucide-react"
import { api, type Item, type ItemState, type Source, type SourceReport } from "@/lib/api"
import { KIND_LABEL, SOURCE_LABEL, VIEWS, dueLabel, groupInbox, snoozeChoices, type View } from "@/lib/inbox"
import { cn } from "@/lib/utils"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Kbd } from "@/components/ui/kbd"
import { ScrollArea } from "@/components/ui/scroll-area"
import { Separator } from "@/components/ui/separator"
import {
  CommandDialog, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList, CommandShortcut,
} from "@/components/ui/command"
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"

const SOURCE_ICON: Record<Source, typeof Mail> = { slack: MessageSquare, gmail: Mail, github: GitPullRequest }
const VIEW_ICON: Record<View, typeof Mail> = { open: Inbox, snoozed: AlarmClock, done: Check, filtered: ListFilter }
const SOURCES: Source[] = ["slack", "gmail", "github"]

const ago = (ts: number) => (ts > 0 ? formatDistanceToNowStrict(new Date(ts * 1000), { addSuffix: true }) : "")

export default function App() {
  const qc = useQueryClient()
  const [view, setView] = useState<View>("open")
  const [source, setSource] = useState<Source | null>(null)
  const [selected, setSelected] = useState<string | null>(null)
  const [palette, setPalette] = useState(false)
  const [snoozeOpen, setSnoozeOpen] = useState(false)
  const [reports, setReports] = useState<SourceReport[]>([])

  const items = useQuery({ queryKey: ["items"], queryFn: api.list, refetchInterval: 60_000 })
  const meta = useQuery({ queryKey: ["meta"], queryFn: api.meta })

  const refresh = useMutation({
    mutationFn: api.refresh,
    onSuccess: (r) => {
      setReports(r)
      qc.invalidateQueries()
      const failed = r.filter((x) => x.error)
      if (failed.length) toast.error(failed.map((x) => `${SOURCE_LABEL[x.source]}: ${x.error}`).join("\n"))
    },
    onError: (e) => toast.error(String(e)),
  })

  // Pull once on launch. The list shows what is already stored while this runs.
  const started = useRef(false)
  useEffect(() => {
    if (!started.current) {
      started.current = true
      refresh.mutate()
    }
  }, [refresh])

  const all = items.data ?? []
  const states = VIEWS.find((v) => v.id === view)!.states
  const inView = useMemo(
    () => all.filter((i) => states.includes(i.state) && (!source || i.source === source)),
    [all, states, source],
  )
  const groups = useMemo(
    () =>
      view === "open"
        ? groupInbox(inView)
        : inView.length
          ? [{ label: "", items: [...inView].sort((a, b) => b.ts - a.ts) }]
          : [],
    [inView, view],
  )
  const ordered = useMemo(() => groups.flatMap((g) => g.items), [groups])
  const current = ordered.find((i) => i.id === selected) ?? ordered[0] ?? null
  const index = current ? ordered.indexOf(current) : -1

  const count = (v: View) => {
    const s = VIEWS.find((x) => x.id === v)!.states
    return all.filter((i) => s.includes(i.state)).length
  }

  const move = (delta: number) => {
    const next = ordered[Math.min(ordered.length - 1, Math.max(0, index + delta))]
    if (next) {
      setSelected(next.id)
      document.getElementById(`row-${next.id}`)?.scrollIntoView({ block: "nearest" })
    }
  }

  const act = async (item: Item | null, to: Exclude<ItemState, "filtered">, until?: Date) => {
    if (!item) return
    const neighbour = ordered[index + 1] ?? ordered[index - 1] ?? null
    try {
      await api.setState(item.id, to, until ? Math.floor(until.getTime() / 1000) : undefined)
      setSelected(neighbour?.id ?? null)
      await qc.invalidateQueries({ queryKey: ["items"] })
      const undoTo = item.state === "filtered" ? null : (item.state as Exclude<ItemState, "filtered">)
      const label = { open: "Moved to inbox", done: "Done", snoozed: "Snoozed", dismissed: "Dismissed" }[to]
      toast(label, {
        description: item.title,
        action: undoTo
          ? {
              label: "Undo",
              onClick: async () => {
                await api.setState(item.id, undoTo, item.snooze_until ?? undefined)
                qc.invalidateQueries({ queryKey: ["items"] })
              },
            }
          : undefined,
      })
    } catch (e) {
      toast.error(String(e))
    }
  }

  const open = (item: Item | null) => item && openUrl(item.url).catch((e) => toast.error(String(e)))
  const isOpenView = view === "open"

  const keys = { enabled: !palette && !snoozeOpen }
  useHotkeys("j, down", () => move(1), { ...keys, preventDefault: true }, [ordered, index])
  useHotkeys("k, up", () => move(-1), { ...keys, preventDefault: true }, [ordered, index])
  useHotkeys("o, enter", () => void open(current), keys, [current])
  useHotkeys("e", () => void act(current, "done"), { enabled: keys.enabled && view !== "done" }, [current, ordered, index])
  useHotkeys("x", () => void act(current, "dismissed"), { enabled: keys.enabled && view !== "done" }, [current, ordered, index])
  useHotkeys("u", () => void act(current, "open"), { enabled: keys.enabled && !isOpenView }, [current, ordered, index])
  useHotkeys("s", () => setSnoozeOpen(true), { enabled: keys.enabled && !!current && isOpenView, preventDefault: true }, [current])
  useHotkeys("r", () => refresh.mutate(), { enabled: keys.enabled && !refresh.isPending })
  useHotkeys("1, 2, 3, 4", (e) => setView(VIEWS[Number(e.key) - 1].id), keys)
  useHotkeys("mod+k", () => setPalette((p) => !p), { preventDefault: true, enableOnFormTags: true })

  const reportFor = (s: Source) => reports.find((r) => r.source === s)
  const snapshotAge = meta.data?.slack_snapshot_at
    ? formatDistanceToNowStrict(parseISO(meta.data.slack_snapshot_at), { addSuffix: true })
    : null

  return (
    <div className="flex h-screen overflow-hidden bg-background text-sm text-foreground">
      {/* ---- Sidebar ---- */}
      <aside className="flex w-56 shrink-0 flex-col border-r bg-sidebar">
        <div className="px-4 pt-5 pb-3 font-heading text-base font-semibold">Decision Inbox</div>
        <nav className="flex flex-col gap-0.5 px-2">
          {VIEWS.map((v) => {
            const Icon = VIEW_ICON[v.id]
            return (
              <button
                key={v.id}
                onClick={() => setView(v.id)}
                className={cn(
                  "flex items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-sidebar-accent",
                  view === v.id && "bg-sidebar-accent font-medium",
                )}
              >
                <Icon className="size-4 text-muted-foreground" />
                <span className="flex-1">{v.label}</span>
                <span className="text-xs tabular-nums text-muted-foreground">{count(v.id) || ""}</span>
              </button>
            )
          })}
        </nav>
        <Separator className="my-3" />
        <div className="px-4 pb-1 text-xs font-medium text-muted-foreground">Sources</div>
        <nav className="flex flex-col gap-0.5 px-2">
          {SOURCES.map((s) => {
            const Icon = SOURCE_ICON[s]
            const r = reportFor(s)
            const n = all.filter((i) => i.source === s && states.includes(i.state)).length
            const note =
              r?.error
                ? s === "slack" ? "snapshot could not be read" : "could not refresh"
                : s === "slack"
                  ? snapshotAge
                    ? `snapshot ${snapshotAge}`
                    : "no snapshot yet"
                  : r?.error
                  ? "could not refresh"
                  : r
                    ? `${r.filtered} filtered out`
                    : ""
            return (
              <button
                key={s}
                title={r?.error ?? undefined}
                onClick={() => setSource(source === s ? null : s)}
                className={cn(
                  "flex items-start gap-2 rounded-md px-2 py-1.5 text-left hover:bg-sidebar-accent",
                  source === s && "bg-sidebar-accent font-medium",
                )}
              >
                <Icon className="mt-0.5 size-4 text-muted-foreground" />
                <span className="flex-1">
                  {SOURCE_LABEL[s]}
                  <span className={cn("block text-xs font-normal text-muted-foreground", r?.error && "text-destructive")}>
                    {note}
                  </span>
                </span>
                <span className="text-xs tabular-nums text-muted-foreground">{n || ""}</span>
              </button>
            )
          })}
        </nav>
        <div className="mt-auto flex flex-col gap-2 p-3">
          <Button variant="outline" size="sm" disabled={refresh.isPending} onClick={() => refresh.mutate()}>
            <RefreshCw className={cn(refresh.isPending && "animate-spin")} />
            {refresh.isPending ? "Refreshing" : "Refresh"}
            {!refresh.isPending && <Kbd className="ml-auto">R</Kbd>}
          </Button>
          <div className="px-1 text-xs text-muted-foreground">
            {meta.data?.last_refresh ? `Updated ${ago(meta.data.last_refresh)}` : "Not refreshed yet"}
            <button className="block underline-offset-2 hover:underline" onClick={() => setPalette(true)}>
              Commands <Kbd>⌘K</Kbd>
            </button>
          </div>
        </div>
      </aside>

      {/* ---- List ---- */}
      <main className="flex min-w-0 flex-1 flex-col border-r">
        <ScrollArea className="min-h-0 flex-1">
          {items.isError ? (
            <Empty title="Could not read the inbox" body={String(items.error)} />
          ) : ordered.length === 0 ? (
            <Empty
              title={isOpenView ? (refresh.isPending ? "Checking your sources" : "Nothing is waiting on you") : "Nothing here"}
              body={
                isOpenView && !refresh.isPending
                  ? "New asks appear after a refresh. Press R to check now."
                  : view === "filtered"
                    ? "Mail and review requests the filter hides will be listed here."
                    : ""
              }
            />
          ) : (
            groups.map((g) => (
              <section key={g.label}>
                {g.label && (
                  <h2 className="sticky top-0 z-10 border-b bg-background/95 px-4 py-1.5 text-xs font-medium text-muted-foreground backdrop-blur">
                    {g.label} <span className="tabular-nums">· {g.items.length}</span>
                  </h2>
                )}
                {g.items.map((it) => (
                  <Row key={it.id} item={it} active={it.id === current?.id} onSelect={() => setSelected(it.id)} onOpen={() => open(it)} />
                ))}
              </section>
            ))
          )}
        </ScrollArea>
      </main>

      {/* ---- Detail ---- */}
      <section className="flex w-[26rem] shrink-0 flex-col">
        {current ? (
          <>
            <ScrollArea className="min-h-0 flex-1">
              <div className="flex flex-col gap-4 p-5">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge variant="secondary">{SOURCE_LABEL[current.source]}</Badge>
                  <Badge variant="outline">{KIND_LABEL[current.kind]}</Badge>
                  {current.due && (
                    <Badge variant={dueLabel(current.due).urgent ? "destructive" : "outline"}>{dueLabel(current.due).text}</Badge>
                  )}
                  {current.sensitive && (
                    <Badge variant="outline"><Lock /> People matter</Badge>
                  )}
                </div>
                <div>
                  <h1 className="font-heading text-base leading-snug font-semibold select-text">{current.title}</h1>
                  <p className="mt-1 text-xs text-muted-foreground">
                    {current.who} · {ago(current.ts)}
                  </p>
                </div>
                {current.detail && <p className="leading-relaxed whitespace-pre-wrap select-text">{current.detail}</p>}
                {current.suggestion && (
                  <div className="rounded-lg border bg-muted/50 p-3">
                    <div className="mb-1 text-xs font-medium text-muted-foreground">Suggested answer</div>
                    <p className="leading-relaxed whitespace-pre-wrap select-text">{current.suggestion}</p>
                  </div>
                )}
                {current.state === "filtered" && current.filter_reason && (
                  <p className="text-xs text-muted-foreground">Filtered out: {current.filter_reason}.</p>
                )}
                {current.state === "snoozed" && current.snooze_until && (
                  <p className="text-xs text-muted-foreground">
                    Back in the inbox {formatDistanceToNowStrict(new Date(current.snooze_until * 1000), { addSuffix: true })}.
                  </p>
                )}
              </div>
            </ScrollArea>
            <div className="flex flex-wrap items-center gap-2 border-t p-3">
              <Button size="sm" onClick={() => open(current)}>
                <ExternalLink /> Open in {SOURCE_LABEL[current.source]} <Kbd>O</Kbd>
              </Button>
              {view !== "done" && (
                <Button size="sm" variant="outline" onClick={() => act(current, "done")}>
                  <Check /> Done <Kbd>E</Kbd>
                </Button>
              )}
              {isOpenView && (
                <DropdownMenu open={snoozeOpen} onOpenChange={setSnoozeOpen}>
                  <DropdownMenuTrigger asChild>
                    <Button size="sm" variant="outline">
                      <AlarmClock /> Snooze <Kbd>S</Kbd>
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="start">
                    {snoozeChoices().map((c) => (
                      <DropdownMenuItem key={c.label} onSelect={() => act(current, "snoozed", c.until)}>
                        {c.label}
                      </DropdownMenuItem>
                    ))}
                  </DropdownMenuContent>
                </DropdownMenu>
              )}
              {!isOpenView && (
                <Button size="sm" variant="outline" onClick={() => act(current, "open")}>
                  <Undo2 /> Move to inbox <Kbd>U</Kbd>
                </Button>
              )}
              {view !== "done" && (
                <Button size="sm" variant="ghost" onClick={() => act(current, "dismissed")}>
                  <X /> Dismiss <Kbd>X</Kbd>
                </Button>
              )}
            </div>
          </>
        ) : (
          <Empty title="Select an item" body="J and K move through the list." />
        )}
      </section>

      {/* ---- Command palette ---- */}
      <CommandDialog open={palette} onOpenChange={setPalette} title="Commands" description="Jump to an item or run an action">
        <CommandInput placeholder="Search asks, people, actions" />
        <CommandList>
          <CommandEmpty>No matches</CommandEmpty>
          <CommandGroup heading="Actions">
            <CommandItem onSelect={() => { setPalette(false); refresh.mutate() }}>
              <RefreshCw /> Refresh all sources <CommandShortcut>R</CommandShortcut>
            </CommandItem>
            {VIEWS.map((v, i) => (
              <CommandItem key={v.id} onSelect={() => { setPalette(false); setView(v.id) }}>
                Go to {v.label} <CommandShortcut>{i + 1}</CommandShortcut>
              </CommandItem>
            ))}
            {meta.data && (
              <CommandItem onSelect={() => { setPalette(false); navigator.clipboard.writeText(meta.data!.data_dir); toast("Copied the data folder path") }}>
                Copy data folder path (rules and Slack snapshot live here)
              </CommandItem>
            )}
          </CommandGroup>
          <CommandGroup heading="Inbox">
            {all.filter((i) => i.state === "open").map((i) => (
              <CommandItem
                key={i.id}
                value={`${i.title} ${i.who} ${i.id}`}
                onSelect={() => { setPalette(false); setView("open"); setSource(null); setSelected(i.id) }}
              >
                <span className="truncate">{i.title}</span>
                <CommandShortcut>{i.who}</CommandShortcut>
              </CommandItem>
            ))}
          </CommandGroup>
        </CommandList>
      </CommandDialog>
    </div>
  )
}

function Row({ item, active, onSelect, onOpen }: { item: Item; active: boolean; onSelect: () => void; onOpen: () => void }) {
  const Icon = SOURCE_ICON[item.source]
  const due = item.due ? dueLabel(item.due) : null
  return (
    <button
      id={`row-${item.id}`}
      onClick={onSelect}
      onDoubleClick={onOpen}
      className={cn(
        "flex w-full items-start gap-3 border-b px-4 py-2.5 text-left outline-none hover:bg-accent/50",
        active && "bg-accent hover:bg-accent",
      )}
    >
      <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1">
        <span className="flex items-baseline gap-2">
          <span className="truncate font-medium">{item.who}</span>
          <span className="ml-auto shrink-0 text-xs text-muted-foreground">{ago(item.ts)}</span>
        </span>
        <span className="line-clamp-2 text-muted-foreground">{item.title}</span>
        {(due || item.state === "filtered") && (
          <span className="mt-1 flex items-center gap-1.5">
            {due && <Badge variant={due.urgent ? "destructive" : "outline"}>{due.text}</Badge>}
            {item.state === "filtered" && <span className="text-xs text-muted-foreground">{item.filter_reason}</span>}
          </span>
        )}
      </span>
    </button>
  )
}

function Empty({ title, body }: { title: string; body: string }) {
  return (
    <div className="flex h-full min-h-64 flex-col items-center justify-center gap-1 p-8 text-center">
      <div className="font-medium">{title}</div>
      {body && <div className="max-w-xs text-muted-foreground">{body}</div>}
    </div>
  )
}
