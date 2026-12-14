import { useEffect, useState } from 'react'
import { useAbortableJson } from './api'
import { AtifViewer } from './components/AtifViewer'
import { HarborCatalog } from './components/HarborCatalog'
import type { AppInfo } from './types'

export function App() {
  const [pathname, setPathname] = useState(() => window.location.pathname)
  const appInfo = useAbortableJson<AppInfo>('/api/config')

  useEffect(() => {
    const onPop = () => setPathname(window.location.pathname)
    window.addEventListener('popstate', onPop)
    return () => window.removeEventListener('popstate', onPop)
  }, [])

  const navigate = (to: string) => {
    window.history.pushState(null, '', to)
    setPathname(window.location.pathname)
  }

  const trialMatch = pathname.match(/^\/trials\/([^/]+)$/)
  if (trialMatch) {
    return (
      <AtifViewer
        trialId={decodeURIComponent(trialMatch[1])}
        appInfo={appInfo.data}
        navigate={navigate}
      />
    )
  }

  return <HarborCatalog appInfo={appInfo.data} navigate={navigate} />
}
