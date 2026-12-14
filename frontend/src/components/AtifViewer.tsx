import { useEffect, useState, type ReactNode } from 'react'
import { ChevronRight } from 'lucide-react'
import { fetchJson } from '../api'
import type { AppInfo, AtifTrajectoryResponse } from '../types'
import { MarkdownContent } from './MarkdownContent'

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v)

type ContentPart =
  | { type: 'text'; text: string }
  | { type: 'media'; kind: string; url: string }
  | { type: 'other'; label: string }

function extractMediaUrl(part: Record<string, unknown>): string | undefined {
  const src = part.source
  if (isRecord(src) && isRecord(src.path) && typeof src.path.__media_url === 'string') {
    return src.path.__media_url
  }
  if (typeof part.__media_url === 'string') return part.__media_url
  return undefined
}

function parseMessageParts(message: unknown): ContentPart[] {
  if (typeof message === 'string') return [{ type: 'text', text: message }]
  if (!Array.isArray(message)) return []
  return message.map((part): ContentPart => {
    if (typeof part === 'string') return { type: 'text', text: part }
    if (isRecord(part)) {
      if (typeof part.text === 'string' && (part.type === 'text' || part.type === undefined)) {
        return { type: 'text', text: part.text }
      }
      const mediaUrl = extractMediaUrl(part)
      if (mediaUrl) {
        return { type: 'media', kind: String(part.type ?? 'image'), url: mediaUrl }
      }
      return { type: 'other', label: typeof part.type === 'string' ? part.type : 'Non-text' }
    }
    return { type: 'other', label: 'Non-text' }
  })
}

function MessageBody({ message }: { message: unknown }) {
  const parts = parseMessageParts(message)
  return (
    <div className="trajectory-message-body">
      {parts.length === 0 && (
        <p className="preview-note">No text content. View JSON for complete message fields.</p>
      )}
      {parts.map((part, index) => {
        if (part.type === 'text') {
          return (
            <div key={index} className="trajectory-text">
              <MarkdownContent text={part.text} />
            </div>
          )
        }
        if (part.type === 'media') {
          return (
            <div key={index} className="atif-media">
              {part.kind === 'audio' ? (
                <audio controls src={part.url} />
              ) : (
                <img src={part.url} alt={`${part.kind} attachment`} loading="lazy" />
              )}
            </div>
          )
        }
        return (
          <p key={index} className="preview-note">
            {part.label} block · available in JSON
          </p>
        )
      })}
    </div>
  )
}

function Details({
  expanded,
  summary,
  preview,
  children,
}: {
  expanded: boolean
  summary: ReactNode
  preview?: string
  children: ReactNode
}) {
  const [open, setOpen] = useState(expanded)
  useEffect(() => setOpen(expanded), [expanded])
  return (
    <details
      className="atif-details"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>
        <span className="atif-detail-label">{summary}</span>
        {!open && preview && <span className="atif-detail-preview">{preview.slice(0, 500)}</span>}
      </summary>
      {open && children}
    </details>
  )
}

function SystemMessage({
  expanded,
  message,
  children,
}: {
  expanded: boolean
  message: unknown
  children: ReactNode
}) {
  const [open, setOpen] = useState(expanded)
  useEffect(() => setOpen(expanded), [expanded])
  const text = parseMessageParts(message)
    .filter((p): p is { type: 'text'; text: string } => p.type === 'text')
    .map((p) => p.text)
    .join('\n')
  const preview = text.split('\n').slice(0, 5).join('\n').slice(0, 600)
  return (
    <div className="atif-system-message">
      {open ? (
        children
      ) : (
        <pre className="wrap atif-system-preview">
          {preview || 'System message'}
          {preview.length < text.length ? '…' : ''}
        </pre>
      )}
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? 'Collapse system prompt' : 'Expand system prompt'}
      </button>
    </div>
  )
}

function scrollWithWheel(element: HTMLElement | null) {
  if (!element) return
  const onWheel = (event: WheelEvent) => {
    if (Math.abs(event.deltaY) <= Math.abs(event.deltaX) || element.scrollWidth <= element.clientWidth)
      return
    event.preventDefault()
    element.scrollLeft += event.deltaY
  }
  element.addEventListener('wheel', onWheel, { passive: false })
  return () => element.removeEventListener('wheel', onWheel)
}

export function AtifViewer({
  trialId,
  appInfo,
  navigate,
}: {
  trialId: string
  appInfo?: AppInfo
  navigate: (to: string) => void
}) {
  const [data, setData] = useState<AtifTrajectoryResponse>()
  const [sourceJson, setSourceJson] = useState<string>()
  const [error, setError] = useState('')
  const [tab, setTab] = useState<'trajectory' | 'json'>('trajectory')
  const [expanded, setExpanded] = useState(false)

  useEffect(() => {
    const controller = new AbortController()
    setData(undefined)
    setSourceJson(undefined)
    setError('')
    setExpanded(false)

    fetchJson<AtifTrajectoryResponse>(
      `/api/trials/${encodeURIComponent(trialId)}/trajectory`,
      { signal: controller.signal },
    )
      .then((res) => {
        if (!controller.signal.aborted) {
          setData(res)
          document.title = `${res.trial.trial_name} · Harbor`
        }
      })
      .catch((reason: unknown) => {
        if (!controller.signal.aborted) {
          setError(reason instanceof Error ? reason.message : String(reason))
        }
      })
    return () => controller.abort()
  }, [trialId])

  useEffect(() => {
    if (tab !== 'json' || sourceJson !== undefined) return
    const controller = new AbortController()
    fetchJson<string>(`/api/trials/${encodeURIComponent(trialId)}/json`, {
      signal: controller.signal,
    })
      .then((raw) => {
        if (!controller.signal.aborted) setSourceJson(raw)
      })
      .catch((reason: unknown) => {
        if (!controller.signal.aborted) {
          setError(reason instanceof Error ? reason.message : String(reason))
        }
      })
    return () => controller.abort()
  }, [tab, trialId, sourceJson])

  const doc = data?.document
  const agent = isRecord(doc?.agent) ? doc.agent : {}
  const metrics = isRecord(doc?.final_metrics) ? doc.final_metrics : {}
  const steps = data?.steps ?? []
  const trial = data?.trial

  return (
    <div className="harbor-shell">
      <header className="harbor-topbar">
        <a
          href="/"
          className="harbor-brand"
          onClick={(e) => {
            e.preventDefault()
            navigate('/')
          }}
        >
          ⚓ Harbor
        </a>
        {appInfo && (
          <span className="harbor-mode-pill">
            {appInfo.mode === 'demo'
              ? 'demo mode'
              : `${appInfo.catalog ? `${appInfo.catalog}.` : ''}${appInfo.schema} · ${appInfo.endpoint ?? 'quack'}`}
          </span>
        )}
      </header>

      <section className="atif-viewer" aria-label="ATIF trajectory viewer">
        <nav className="harbor-breadcrumb" aria-label="Breadcrumb">
          <a
            href="/"
            onClick={(e) => {
              e.preventDefault()
              navigate('/')
            }}
          >
            Jobs
          </a>
          {trial && (
            <>
              <ChevronRight size={13} />
              <a
                href={`/?job=${encodeURIComponent(trial.job_id)}&tab=trials`}
                onClick={(e) => {
                  e.preventDefault()
                  navigate(`/?job=${encodeURIComponent(trial.job_id)}&tab=trials`)
                }}
              >
                {trial.job_name}
              </a>
              <ChevronRight size={13} />
              <span>{trial.trial_name}</span>
            </>
          )}
        </nav>

        <header className="atif-heading">
          <div>
            {data && (
              <p className="atif-meta" style={{ margin: 0 }}>
                ATIF trajectory · Trial {data.trial_index + 1} of{' '}
                {data.total_job_trials.toLocaleString()}
              </p>
            )}
            <h1>{String(doc?.trajectory_id ?? trial?.trial_name ?? trialId)}</h1>
            <p className="atif-meta">
              {[
                agent.name ?? trial?.agent_name,
                agent.version,
                agent.model_name ?? trial?.model_name,
                trial?.reward != null ? `Reward ${trial.reward}` : null,
                trial?.exception_type,
              ]
                .filter(Boolean)
                .map(String)
                .join(' · ')}
            </p>
          </div>

          <nav aria-label="Trajectory navigation">
            <button
              disabled={!data?.prev_trial_id}
              onClick={() =>
                data?.prev_trial_id &&
                navigate(`/trials/${encodeURIComponent(data.prev_trial_id)}`)
              }
            >
              ← Previous trial
            </button>
            <button
              disabled={!data?.next_trial_id}
              onClick={() =>
                data?.next_trial_id &&
                navigate(`/trials/${encodeURIComponent(data.next_trial_id)}`)
              }
            >
              Next trial →
            </button>
          </nav>
        </header>

        <div className="atif-tabs" role="tablist" aria-label="Trajectory view">
          <button
            role="tab"
            aria-selected={tab === 'trajectory'}
            onClick={() => setTab('trajectory')}
          >
            Trajectory
          </button>
          <button role="tab" aria-selected={tab === 'json'} onClick={() => setTab('json')}>
            JSON
          </button>
        </div>

        {error && (
          <div className="harbor-error" role="alert">
            {error}
          </div>
        )}
        {!data && !error && <p role="status">Loading trajectory…</p>}
        {tab === 'json' &&
          (sourceJson !== undefined ? (
            <pre className="atif-json wrap">{sourceJson}</pre>
          ) : (
            !error && <p role="status">Loading raw JSON…</p>
          ))}

        {data && tab === 'trajectory' && (
          <>
            <div className="atif-summary">
              <div>
                <h2>Trajectory</h2>
                <p>
                  {steps.length.toLocaleString()} steps
                  {typeof metrics.total_cost_usd === 'number' &&
                    ` · $${metrics.total_cost_usd.toFixed(4)} total`}
                  {typeof metrics.total_prompt_tokens === 'number' &&
                    ` · ${metrics.total_prompt_tokens.toLocaleString()} input tokens`}
                  {typeof metrics.total_completion_tokens === 'number' &&
                    ` · ${metrics.total_completion_tokens.toLocaleString()} output tokens`}
                </p>
              </div>
              <button onClick={() => setExpanded(!expanded)}>
                {expanded ? 'Collapse all' : 'Expand all'}
              </button>
            </div>

            {typeof doc?.notes === 'string' && doc.notes && (
              <Details expanded={false} summary="Notes">
                <MessageBody message={doc.notes} />
              </Details>
            )}

            {steps.length > 0 && (
              <nav
                className="atif-step-navigation"
                aria-label="Step navigation"
                ref={scrollWithWheel}
              >
                {steps.map((step, index) => (
                  <a
                    key={index}
                    href={`#atif-step-${index}`}
                    title={String(step.timestamp ?? step.source)}
                  >
                    #{String(step.step_id ?? index + 1)}
                  </a>
                ))}
              </nav>
            )}

            <ol className="atif-steps" aria-label="Trajectory steps">
              {steps.map((step, index) => {
                const calls = Array.isArray(step.tool_calls) ? step.tool_calls : []
                const results =
                  isRecord(step.observation) && Array.isArray(step.observation.results)
                    ? step.observation.results
                    : []
                const stepMetrics = isRecord(step.metrics) ? step.metrics : {}
                const stepId = step.step_id ?? index + 1
                const roleClass = ['agent', 'assistant', 'user'].includes(step.source)
                  ? `trajectory-source-${step.source}`
                  : ''

                return (
                  <li key={`${trialId}-${index}`} id={`atif-step-${index}`}>
                    <article
                      className="trajectory-message"
                      aria-label={`Step ${stepId}: ${step.source}`}
                    >
                      <header className="trajectory-message-header">
                        <span className={`trajectory-source-badge ${roleClass}`}>
                          #{String(stepId)} ·{' '}
                          {step.source === 'agent'
                            ? String(agent.name ?? trial?.agent_name ?? 'agent')
                            : step.source}
                        </span>
                        <span>
                          {[
                            step.timestamp,
                            step.model_name,
                            typeof stepMetrics.cost_usd === 'number' &&
                              `$${stepMetrics.cost_usd.toFixed(4)}`,
                          ]
                            .filter(Boolean)
                            .map(String)
                            .join(' · ')}
                        </span>
                      </header>

                      {typeof step.reasoning_content === 'string' && step.reasoning_content && (
                        <Details
                          expanded={expanded}
                          summary="Reasoning"
                          preview={step.reasoning_content}
                        >
                          <MessageBody message={step.reasoning_content} />
                        </Details>
                      )}

                      {step.source === 'system' ? (
                        <SystemMessage expanded={expanded} message={step.message}>
                          <MessageBody message={step.message} />
                        </SystemMessage>
                      ) : (
                        <MessageBody message={step.message} />
                      )}

                      {calls.map(
                        (call, callIndex) =>
                          isRecord(call) && (
                            <Details
                              key={callIndex}
                              expanded={expanded}
                              preview={String(call.arguments_json ?? '')}
                              summary={
                                <>
                                  Tool · {String(call.function_name ?? 'unknown')}{' '}
                                  <small>{String(call.tool_call_id ?? '')}</small>
                                </>
                              }
                            >
                              <pre className="wrap">{String(call.arguments_json ?? '')}</pre>
                            </Details>
                          ),
                      )}

                      {results.map(
                        (result, resultIndex) =>
                          isRecord(result) && (
                            <Details
                              key={resultIndex}
                              expanded={expanded}
                              summary={`Observation${
                                typeof result.source_call_id === 'string'
                                  ? ` · ${result.source_call_id}`
                                  : ''
                              }`}
                            >
                              <MessageBody message={result.content} />
                              {Array.isArray(result.subagent_trajectory_ref) &&
                                result.subagent_trajectory_ref.length > 0 && (
                                  <pre className="wrap">
                                    {JSON.stringify(result.subagent_trajectory_ref, null, 2)}
                                  </pre>
                                )}
                            </Details>
                          ),
                      )}
                    </article>
                  </li>
                )
              })}
            </ol>
          </>
        )}
      </section>
    </div>
  )
}
