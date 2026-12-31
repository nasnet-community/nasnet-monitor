import { create } from 'zustand'

import type { SignalHistory } from '@/data/signal'

export const SIGNAL_PERIODS = [
  { hours: 24, label: '24 hours' },
  { hours: 24 * 7, label: '7 days' },
] as const

interface SignalState {
  hours: number
  history: SignalHistory | null
  failed: boolean
  set: (partial: Partial<Pick<SignalState, 'hours' | 'history' | 'failed'>>) => void
}

export const useSignalStore = create<SignalState>((set) => ({
  hours: SIGNAL_PERIODS[0].hours,
  history: null,
  failed: false,
  set: (partial) => set(partial),
}))
