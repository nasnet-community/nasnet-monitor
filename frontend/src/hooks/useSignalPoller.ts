import { useEffect } from 'react'

import { fetchSignalHistory } from '@/lib/api'
import { useAppStore } from '@/store/appStore'
import { useSignalStore } from '@/store/signalStore'

const POLL_MS = 30_000

export function useSignalPoller() {
  const liveData = useAppStore((s) => s.liveData)
  const hours = useSignalStore((s) => s.hours)

  useEffect(() => {
    if (!liveData) return
    let cancelled = false
    let timer: ReturnType<typeof setTimeout>

    const tick = async () => {
      try {
        const history = await fetchSignalHistory(hours)
        if (!cancelled) useSignalStore.getState().set({ history: history ?? null, failed: false })
      } catch {
        if (!cancelled) useSignalStore.getState().set({ failed: true })
      }
      if (!cancelled) timer = setTimeout(tick, POLL_MS)
    }

    void tick()
    return () => {
      cancelled = true
      clearTimeout(timer)
    }
  }, [liveData, hours])
}
