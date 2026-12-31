import { useMemo } from 'react'

import { LineChart, type LineBand } from '@/components/charts/LineChart'
import { Card } from '@/components/ui/card'
import { toSignalChart, type SignalSeverity } from '@/data/signal'
import { cn } from '@/lib/utils'
import { useAppStore } from '@/store/appStore'
import { SIGNAL_PERIODS, useSignalStore } from '@/store/signalStore'

const BAND_COLORS: Record<SignalSeverity, string> = {
  info: 'var(--status-idle)',
  warning: 'var(--status-warn)',
  critical: 'var(--status-danger)',
}

const LABEL_COUNT = 5

function axisLabel(t: number, hours: number): string {
  const date = new Date(t * 1000)
  return hours > 24
    ? date.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
    : date.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
}

function pointLabel(t: number): string {
  return new Date(t * 1000).toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  })
}

export function SignalHistoryCard() {
  const { hours, history, failed, set } = useSignalStore()
  const dishAddress = useAppStore((s) => s.dishAddress)
  const chart = useMemo(() => (history ? toSignalChart(history, hours) : null), [history, hours])

  const bands: LineBand[] =
    chart?.bands.map((b) => ({ from: b.from, to: b.to, color: BAND_COLORS[b.severity] })) ?? []
  const xLabels = chart
    ? Array.from({ length: LABEL_COUNT }, (_, i) =>
        axisLabel(
          chart.times[Math.round((i / (LABEL_COUNT - 1)) * (chart.times.length - 1))],
          hours
        )
      )
    : []
  const hasSignal = chart?.signal.some((v) => v != null) ?? false
  const hasSats = chart?.sats.some((v) => v != null) ?? false
  const satsMax = Math.max(15, Math.ceil(Math.max(0, ...(chart?.sats ?? []).map(Number)) / 5) * 5)
  const xTooltip = (i: number) => (chart ? pointLabel(chart.times[i]) : '')

  return (
    <Card className="px-4 py-[18px] sm:px-6 sm:py-[22px]">
      <div className="mb-[18px] flex flex-wrap items-center justify-between gap-3">
        <div className="text-[15px] font-semibold">Signal history</div>
        <div className="flex rounded-full border border-border bg-card2 p-0.5">
          {SIGNAL_PERIODS.map((period) => (
            <button
              key={period.hours}
              aria-pressed={hours === period.hours}
              onClick={() => set({ hours: period.hours })}
              className={cn(
                'rounded-full px-3 py-1 text-[12px] font-medium text-muted-foreground transition-colors hover:text-foreground',
                hours === period.hours && 'bg-[var(--nav-active)] text-foreground'
              )}
            >
              {period.label}
            </button>
          ))}
        </div>
      </div>

      {!hasSignal && !hasSats ? (
        <div className="text-[13px] text-faint">
          {failed
            ? 'The signal history could not be loaded.'
            : 'No history yet. The first values appear after about five minutes.'}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-[22px] lg:grid-cols-2">
          <div>
            <div className="mb-2 text-[12.5px] text-muted-foreground">Signal above noise</div>
            {hasSignal ? (
              <LineChart
                series={[
                  {
                    key: 'signal',
                    label: 'Signal above noise',
                    data: chart?.signal ?? [],
                    color: '#22c55e',
                  },
                ]}
                bands={bands}
                yMax={100}
                viewWidth={560}
                viewHeight={200}
                gridValues={[0, 25, 50, 75, 100]}
                xLabels={xLabels}
                strokeWidth={2}
                unit="%"
                xTooltip={xTooltip}
              />
            ) : (
              <div className="text-[13px] text-faint">This dish does not report it.</div>
            )}
          </div>
          <div>
            <div className="mb-2 text-[12.5px] text-muted-foreground">GPS satellites</div>
            {hasSats ? (
              <LineChart
                series={[
                  {
                    key: 'sats',
                    label: 'GPS satellites',
                    data: chart?.sats ?? [],
                    color: '#3f8cff',
                  },
                ]}
                bands={bands}
                yMax={satsMax}
                viewWidth={560}
                viewHeight={200}
                gridValues={Array.from({ length: satsMax / 5 + 1 }, (_, i) => i * 5)}
                xLabels={xLabels}
                strokeWidth={2}
                xTooltip={xTooltip}
              />
            ) : (
              <div className="text-[13px] text-faint">This dish does not report it.</div>
            )}
          </div>
        </div>
      )}

      {history && dishAddress && history.dishAddress !== dishAddress && (
        <div className="mt-3 text-[12.5px] text-faint">
          Recorded for the dish at {history.dishAddress}.
        </div>
      )}
    </Card>
  )
}
