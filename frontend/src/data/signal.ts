export type SignalEventKind =
  'gps-lost' | 'gps-off' | 'low-signal' | 'unstable-connection' | 'location-changed'

export type SignalSeverity = 'info' | 'warning' | 'critical'

/** Times are Unix seconds. */
export interface SignalEvent {
  id: number
  kind: SignalEventKind
  severity: SignalSeverity
  startedAt: number
  endedAt?: number
}

export interface SignalPoint {
  t: number
  sats?: number
  gps?: number
  signal?: number
  loss?: number
  outages: number
}

export interface SignalHistory {
  dishAddress: string
  now: number
  /** Seconds one point covers. */
  width: number
  points: SignalPoint[]
  events: SignalEvent[]
}

const EVENT_LABELS: Record<SignalEventKind, string> = {
  'gps-lost': 'GPS signal lost',
  'gps-off': 'GPS switched off',
  'low-signal': 'Signal lost in noise',
  'unstable-connection': 'Unstable connection',
  'location-changed': 'Unexpected location',
}

export function signalEventLabel(kind: SignalEventKind): string {
  return EVENT_LABELS[kind] ?? kind
}

/** Events that point to interference and are still going on. */
export function openAlerts(history: SignalHistory | null): SignalEvent[] {
  return history?.events.filter((e) => e.endedAt == null && e.kind !== 'gps-off') ?? []
}

export function eventDurationS(event: SignalEvent, now: number): number {
  return Math.max(0, (event.endedAt ?? now) - event.startedAt)
}

export interface ChartBand {
  from: number
  to: number
  severity: SignalSeverity
}

export interface SignalChartData {
  /** Start of each slot, in Unix seconds. */
  times: number[]
  signal: (number | null)[]
  sats: (number | null)[]
  /** Events as positions on the slots. */
  bands: ChartBand[]
}

/** Lays the points out on an even time axis, with gaps where nothing was recorded. */
export function toSignalChart(history: SignalHistory, hours: number): SignalChartData {
  const { width, now } = history
  const last = Math.floor(now / width) * width
  const count = Math.max(2, Math.ceil((hours * 3600) / width))
  const first = last - (count - 1) * width
  const byTime = new Map(history.points.map((p) => [p.t, p]))
  const times = Array.from({ length: count }, (_, i) => first + i * width)
  const position = (t: number) => Math.min(count - 1, Math.max(0, (t - first) / width))
  return {
    times,
    signal: times.map((t) => byTime.get(t)?.signal ?? null),
    sats: times.map((t) => byTime.get(t)?.sats ?? null),
    bands: history.events
      .filter((e) => (e.endedAt ?? now) >= first)
      .map((e) => ({
        from: position(e.startedAt),
        to: position(e.endedAt ?? now),
        severity: e.severity,
      })),
  }
}
