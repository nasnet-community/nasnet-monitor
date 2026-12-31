import { formatDuration, formatWhen } from '@/components/stats/outageFormat'
import { Badge, type BadgeProps } from '@/components/ui/badge'
import { Card } from '@/components/ui/card'
import { Notice } from '@/components/ui/notice'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { eventDurationS, openAlerts, signalEventLabel, type SignalSeverity } from '@/data/signal'
import { useSignalStore } from '@/store/signalStore'

const SEVERITIES: Record<SignalSeverity, { label: string; variant: BadgeProps['variant'] }> = {
  info: { label: 'Info', variant: 'secondary' },
  warning: { label: 'Warning', variant: 'warn' },
  critical: { label: 'Critical', variant: 'danger' },
}

const ONGOING = <span className="font-medium text-foreground">Ongoing</span>

export function SecurityEventsCard() {
  const history = useSignalStore((s) => s.history)
  const events = history?.events ?? []
  const jamming = openAlerts(history).some((e) => e.severity === 'critical')

  return (
    <Card className="px-4 py-[18px] sm:px-6 sm:py-[22px]">
      <div className="mb-[18px] text-[15px] font-semibold">Security events</div>

      {jamming && (
        <div className="mb-[18px]">
          <Notice tone="warn">
            Several signs of interference at once. The dish may be jammed.
          </Notice>
        </div>
      )}

      {events.length === 0 ? (
        <div className="text-[13px] text-faint">No signs of jamming in this period.</div>
      ) : (
        <Table>
          <TableHeader>
            <TableRow className="hover:bg-transparent">
              <TableHead>Event</TableHead>
              <TableHead>Severity</TableHead>
              <TableHead className="hidden text-right sm:table-cell">Duration</TableHead>
              <TableHead className="text-right">Started</TableHead>
              <TableHead className="hidden text-right sm:table-cell">Ended</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {events.map((e) => (
              <TableRow key={e.id}>
                <TableCell className="font-medium">{signalEventLabel(e.kind)}</TableCell>
                <TableCell>
                  <Badge variant={SEVERITIES[e.severity].variant}>
                    {SEVERITIES[e.severity].label}
                  </Badge>
                </TableCell>
                <TableCell className="hidden whitespace-nowrap text-right font-mono-nums font-medium sm:table-cell">
                  {formatDuration(eventDurationS(e, history?.now ?? e.startedAt))}
                </TableCell>
                <TableCell className="whitespace-nowrap text-right font-mono-nums text-faint">
                  {formatWhen(e.startedAt * 1000)}
                  <div className="sm:hidden">
                    {e.endedAt == null
                      ? ONGOING
                      : `for ${formatDuration(eventDurationS(e, e.endedAt))}`}
                  </div>
                </TableCell>
                <TableCell className="hidden whitespace-nowrap text-right font-mono-nums text-faint sm:table-cell">
                  {e.endedAt == null ? ONGOING : formatWhen(e.endedAt * 1000)}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </Card>
  )
}
