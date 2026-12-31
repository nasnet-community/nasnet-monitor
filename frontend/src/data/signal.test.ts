import { describe, expect, it } from 'vitest'

import { eventDurationS, openAlerts, toSignalChart, type SignalHistory } from './signal'

const history: SignalHistory = {
  dishAddress: '192.168.100.1:9200',
  now: 3700,
  width: 300,
  points: [
    { t: 3000, sats: 14, signal: 100, outages: 0 },
    { t: 3600, sats: 3, signal: 40, outages: 2 },
  ],
  events: [
    { id: 3, kind: 'gps-off', severity: 'info', startedAt: 3500 },
    { id: 2, kind: 'gps-lost', severity: 'warning', startedAt: 3300 },
    { id: 1, kind: 'low-signal', severity: 'info', startedAt: 0, endedAt: 60 },
  ],
}

describe('toSignalChart', () => {
  it('leaves gaps where nothing was recorded', () => {
    const chart = toSignalChart(history, 1)
    expect(chart.times).toHaveLength(12)
    expect(chart.times[11]).toBe(3600)
    expect(chart.sats.slice(9)).toEqual([14, null, 3])
    expect(chart.signal.slice(9)).toEqual([100, null, 40])
  })

  it('places events on the time axis and drops those before it', () => {
    const chart = toSignalChart(history, 1)
    expect(chart.bands).toHaveLength(2)
    expect(chart.bands[1]).toEqual({ from: 10, to: 11, severity: 'warning' })
  })
})

it('counts open events as alerts, except for GPS that was switched off', () => {
  expect(openAlerts(history).map((e) => e.id)).toEqual([2])
  expect(openAlerts(null)).toEqual([])
})

it('measures an open event up to now', () => {
  expect(eventDurationS(history.events[1], history.now)).toBe(400)
  expect(eventDurationS(history.events[2], history.now)).toBe(60)
})
