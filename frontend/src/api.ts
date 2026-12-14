import { useEffect, useState } from 'react'

export async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, init)
  if (!res.ok) {
    let message = `HTTP ${res.status}`
    try {
      const body = (await res.json()) as { error?: string }
      if (body.error) message = body.error
    } catch {
      /* ignore non-JSON error body */
    }
    throw new Error(message)
  }
  return (await res.json()) as T
}

export function useAbortableJson<T>(url: string | undefined) {
  const [data, setData] = useState<T | undefined>(undefined)
  const [error, setError] = useState<string>('')
  const [loading, setLoading] = useState<boolean>(Boolean(url))

  useEffect(() => {
    if (!url) {
      setData(undefined)
      setError('')
      setLoading(false)
      return
    }
    const controller = new AbortController()
    setLoading(true)
    setError('')
    fetchJson<T>(url, { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) {
          setData(value)
          setLoading(false)
        }
      })
      .catch((reason: unknown) => {
        if (!controller.signal.aborted) {
          setData(undefined)
          setError(reason instanceof Error ? reason.message : String(reason))
          setLoading(false)
        }
      })
    return () => controller.abort()
  }, [url])

  return { data, error, loading }
}
