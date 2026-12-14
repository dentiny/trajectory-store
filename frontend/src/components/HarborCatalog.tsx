import { useEffect, useState } from 'react'
import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  RefreshCw,
  Search,
} from 'lucide-react'
import { useAbortableJson } from '../api'
import type { AppInfo, Filters, Job, JobDetail, Page, Row, Task } from '../types'
import { JobEvaluations } from './JobEvaluations'
import { JobStatus } from './JobStatus'

type Column = {
  key: string
  title: string
  format?: 'date' | 'cost' | 'duration' | 'percent'
  sortable?: boolean
  hidden?: boolean
}

const JOB_COLUMNS: Column[] = [
  { key: 'job_name', title: 'Job Name' },
  { key: 'status', title: 'Status' },
  { key: 'datasets', title: 'Source', sortable: false },
  { key: 'agents', title: 'Agents', sortable: false },
  { key: 'providers', title: 'Providers', sortable: false, hidden: true },
  { key: 'models', title: 'Models', sortable: false },
  { key: 'result_score', title: 'Result', sortable: false },
  { key: 'n_total_trials', title: 'Trials (completed/total)' },
  { key: 'n_errored_trials', title: 'Errors' },
  { key: 'total_input_tokens', title: 'Uncached Input Tokens', hidden: true },
  { key: 'total_cached_input_tokens', title: 'Cached Input Tokens', hidden: true },
  { key: 'cache_input_rate', title: 'Cache Hit Rate', format: 'percent' },
  { key: 'total_output_tokens', title: 'Output Tokens', hidden: true },
  { key: 'cost_usd', title: 'Cost USD', format: 'cost' },
  { key: 'started_at', title: 'Started', format: 'date' },
  { key: 'duration_ms', title: 'Duration', format: 'duration' },
  { key: 'environment_type', title: 'Environment', hidden: true },
]

const TASK_COLUMNS: Column[] = [
  { key: 'task_name', title: 'Task' },
  { key: 'source', title: 'Source' },
  { key: 'agent_name', title: 'Agent' },
  { key: 'model_provider', title: 'Provider' },
  { key: 'model_name', title: 'Model' },
  { key: 'n_trials', title: 'Trials' },
  { key: 'n_completed', title: 'Completed', hidden: true },
  { key: 'n_errors', title: 'Errors' },
  { key: 'avg_reward', title: 'Reward' },
  { key: 'avg_duration_ms', title: 'Avg Duration', format: 'duration' },
  { key: 'avg_input_tokens', title: 'Avg Uncached Input Tokens' },
  { key: 'avg_cached_input_tokens', title: 'Avg Cached Input Tokens', hidden: true },
  { key: 'avg_output_tokens', title: 'Avg Output Tokens' },
  { key: 'cache_input_rate', title: 'Cache Hit Rate', format: 'percent' },
  { key: 'avg_cost_usd', title: 'Avg Cost USD', format: 'cost' },
  { key: 'exception_types', title: 'Exceptions', hidden: true },
]

const TRIAL_COLUMNS: Column[] = [
  { key: 'trial_name', title: 'Trial' },
  { key: 'task_name', title: 'Task' },
  { key: 'agent_name', title: 'Agent' },
  { key: 'model_provider', title: 'Provider' },
  { key: 'model_name', title: 'Model' },
  { key: 'source', title: 'Source', hidden: true },
  { key: 'reward', title: 'Reward' },
  { key: 'duration_ms', title: 'Duration', format: 'duration' },
  { key: 'started_at', title: 'Started', format: 'date' },
  { key: 'input_tokens', title: 'Uncached Input Tokens' },
  { key: 'cached_input_tokens', title: 'Cached Input Tokens', hidden: true },
  { key: 'cache_input_rate', title: 'Cache Hit Rate', format: 'percent' },
  { key: 'output_tokens', title: 'Output Tokens' },
  { key: 'cost_usd', title: 'Cost USD', format: 'cost' },
]

const DATE_OPTIONS = [
  { value: 'today', label: 'Last 24 hours' },
  { value: 'week', label: 'Last 7 days' },
  { value: 'month', label: 'Last 30 days' },
]

const FILTERS = [
  ['agent', 'agents', 'All agents'],
  ['provider', 'providers', 'All providers'],
  ['model', 'models', 'All models'],
] as const

function valueText(value: unknown, format?: Column['format']): string {
  if (value == null) return '—'
  if (Array.isArray(value)) return value.join(', ') || '—'
  if (format === 'date') return new Date(String(value)).toLocaleString()
  if (typeof value === 'number') {
    if (format === 'percent') return `${(value * 100).toFixed(1)}%`
    if (format === 'cost') return `$${value.toFixed(4)}`
    if (format === 'duration') {
      const seconds = Math.round(value / 1000)
      return seconds >= 60 ? `${Math.floor(seconds / 60)}m ${seconds % 60}s` : `${seconds}s`
    }
    return value.toLocaleString(undefined, { maximumFractionDigits: 3 })
  }
  return String(value)
}

function cacheUsageTitle(row: Row): string {
  const reporting = Reflect.get(row, 'cache_reporting_trials')
  const total = Reflect.get(row, 'cache_total_trials') ?? Reflect.get(row, 'n_trials')
  return typeof reporting === 'number' && typeof total === 'number'
    ? `${reporting}/${total} trials report valid cache usage. Cached / total input tokens, weighted by tokens.`
    : 'Cached input tokens / total input tokens.'
}

function filterLabel(value: string | null) {
  if (value === null) return null
  try {
    const decoded: unknown = JSON.parse(value)
    return typeof decoded === 'string' ? decoded : null
  } catch {
    return value
  }
}

function taskUrl(jobId: string, task: Task) {
  const query = new URLSearchParams({ job: jobId, tab: 'trials' })
  if (task.task_name === null) query.set('task', 'null')
  else query.set('task_name', task.task_name)
  if (task.agent_name === null) query.set('agent', 'null')
  else query.set('agent_name', task.agent_name)
  for (const [key, value] of [
    ['source', task.source],
    ['provider', task.model_provider],
    ['model', task.model_name],
  ] as const) {
    query.set(key, JSON.stringify(value))
  }
  return `/?${query}`
}

type SelectOption = { value: string; label?: string; count?: number | null }

function MultiSelect({
  name,
  label,
  options,
  selected,
}: {
  name: string
  label: string
  options: SelectOption[]
  selected: string[]
}) {
  const [search, setSearch] = useState('')
  const count = selected.filter(Boolean).length + (name === 'column' ? 1 : 0)
  const choices: SelectOption[] = [
    ...options,
    ...selected
      .filter((value) => value && !options.some((option) => option.value === value))
      .map((value) => ({ value })),
  ]
  return (
    <details
      className="harbor-select"
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || !event.currentTarget.open) return
        event.preventDefault()
        event.currentTarget.open = false
        event.currentTarget.querySelector('summary')?.focus()
      }}
    >
      <summary>
        {label}
        {count > 0 && <span className="harbor-count">{count}</span>}
        <ChevronDown size={13} />
      </summary>
      <div className="harbor-options">
        <input
          aria-label={`Search ${label.toLowerCase()}`}
          placeholder="Search..."
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
        {choices.map((option) => (
          <label
            key={option.value}
            hidden={!`${option.label ?? option.value}`.toLowerCase().includes(search.toLowerCase())}
          >
            <input
              type="checkbox"
              name={name}
              aria-label={option.label ?? option.value}
              value={option.value}
              defaultChecked={selected.includes(option.value)}
            />
            <span>{option.label ?? option.value}</span>
            {option.count != null && <small>{option.count}</small>}
          </label>
        ))}
        {!choices.length && <p>No options available.</p>}
      </div>
    </details>
  )
}

export function HarborCatalog({
  appInfo,
  navigate,
}: {
  appInfo?: AppInfo
  navigate: (to: string) => void
}) {
  const [query, setQuery] = useState(() => new URLSearchParams(window.location.search))

  useEffect(() => {
    const restore = () => setQuery(new URLSearchParams(window.location.search))
    window.addEventListener('popstate', restore)
    return () => window.removeEventListener('popstate', restore)
  }, [])

  const change = (next: URLSearchParams) => {
    const qs = next.toString()
    const target = qs ? `/?${qs}` : '/'
    window.history.pushState(null, '', target)
    setQuery(next)
  }

  const jobId = query.get('job')
  const taskName = jobId ? query.get('task_name') : null
  const selectedTab = query.get('tab')
  const tab = jobId
    ? selectedTab && ['trials', 'config'].includes(selectedTab)
      ? selectedTab
      : 'results'
    : 'jobs'
  const view = tab === 'trials' ? 'trials' : jobId ? 'tasks' : 'jobs'
  const page = Math.max(1, Number(query.get('page')) || 1)
  const pageSize = [25, 50, 100].find((size) => size === Number(query.get('page_size'))) ?? 25
  const allColumns = view === 'jobs' ? JOB_COLUMNS : view === 'tasks' ? TASK_COLUMNS : TRIAL_COLUMNS
  const sortBy = query.get('sort_by') ?? (view === 'tasks' ? 'task_name' : 'started_at')
  const sortOrder = query.get('sort_order') ?? (query.has('sort_by') || view === 'tasks' ? 'asc' : 'desc')
  const visible = query.has('column')
    ? query.getAll('column')
    : allColumns.filter((column) => !column.hidden).map((column) => column.key)
  const columns = allColumns.filter((column, index) => index === 0 || visible.includes(column.key))

  const jobPath = jobId ? `/api/jobs/${encodeURIComponent(jobId)}` : undefined
  const job = useAbortableJson<JobDetail>(jobPath)
  const filters = useAbortableJson<Filters>(
    tab !== 'config' ? (jobPath ? `${jobPath}/tasks/filters` : '/api/jobs/filters') : undefined,
  )

  const parameters = new URLSearchParams(query)
  for (const name of ['job', 'tab', 'column']) parameters.delete(name)
  parameters.set('page', String(page))
  parameters.set('page_size', String(pageSize))
  if (jobId && view === 'trials') parameters.set('job_id', jobId)

  const path = view === 'tasks' ? `${jobPath}/tasks` : `/api/${view}`
  const records = useAbortableJson<Page>(tab !== 'config' ? `${path}?${parameters}` : undefined)
  const error = job.error || filters.error || records.error
  const title = taskName ?? (jobId ? job.data?.job_name ?? 'Job' : 'Jobs')

  useEffect(() => {
    document.title = `${title} · Harbor`
  }, [title])

  const filterDefinitions: readonly (readonly [string, string, string])[] = jobId
    ? [...FILTERS, ['task', 'tasks', 'All tasks'] as const]
    : FILTERS

  const rowUrl = (row: Row) => {
    if ('trial_id' in row) return `/trials/${encodeURIComponent(row.trial_id)}`
    if ('task_name' in row && !('job_id' in row)) return taskUrl(jobId!, row as Task)
    const j = row as Job
    return `/?job=${encodeURIComponent(j.job_id)}${j.metadata_status === 'partial' ? '&tab=trials' : ''}`
  }

  const sort = (key: string) => {
    const next = new URLSearchParams(query)
    next.set('sort_by', key)
    next.set('sort_order', sortBy === key && sortOrder !== 'desc' ? 'desc' : 'asc')
    next.set('page', '1')
    change(next)
  }

  const paginate = (nextPage: number) => {
    const next = new URLSearchParams(query)
    next.set('page', String(nextPage))
    change(next)
  }

  return (
    <div className="harbor-shell">
      <header className="harbor-topbar">
        <a
          href="/"
          className="harbor-brand"
          onClick={(e) => {
            e.preventDefault()
            change(new URLSearchParams())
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
      <main className="harbor-page">
        <nav className="harbor-breadcrumb" aria-label="Breadcrumb">
          <a
            href="/"
            onClick={(e) => {
              e.preventDefault()
              change(new URLSearchParams())
            }}
          >
            Jobs
          </a>
          {jobId && (
            <>
              <ChevronRight size={13} />
              <a
                href={`/?job=${encodeURIComponent(jobId)}`}
                onClick={(e) => {
                  e.preventDefault()
                  change(new URLSearchParams({ job: jobId }))
                }}
              >
                {job.data?.job_name ?? jobId}
              </a>
            </>
          )}
          {taskName && (
            <>
              <ChevronRight size={13} />
              <span>{taskName}</span>
            </>
          )}
        </nav>

        <div className="harbor-heading">
          <div className="harbor-job-title">
            <h1>{title}</h1>
            {job.data && !taskName && <JobStatus status={job.data.status} />}
          </div>
          <button onClick={() => window.location.reload()} title="Refresh">
            <RefreshCw size={14} />
            Refresh
          </button>
        </div>

        <p className="harbor-subtitle">
          {taskName
            ? [
                query.get('agent_name'),
                ...['provider', 'model', 'source'].map((name) => filterLabel(query.get(name))),
              ]
                .filter(Boolean)
                .join(' · ')
            : jobId
              ? [
                  job.data?.started_at ? new Date(job.data.started_at).toLocaleString() : null,
                  job.data?.source_uri,
                ]
                  .filter(Boolean)
                  .join(' · ')
              : 'Browse and inspect agent runs stored in DuckDB & Lance'}
        </p>

        {job.data && (job.data.config == null || job.data.result == null) && (
          <p className="harbor-subtitle">
            Imported trajectories. Source config and results are unavailable; missing values are shown as —.
          </p>
        )}

        {job.data && !taskName && (
          <div className="harbor-metrics">
            {[
              [
                'Trials (completed/total)',
                `${valueText(job.data.n_completed_trials)}/${valueText(job.data.n_total_trials)}`,
              ],
              ['Imported Trials', job.data.n_trials],
              ['Errors', job.data.n_errored_trials],
              ['Cost USD', valueText(job.data.cost_usd, 'cost')],
            ].map(([label, value]) => (
              <div key={String(label)}>
                <span>{label}</span>
                <strong>{value ?? '—'}</strong>
              </div>
            ))}
            <div title={cacheUsageTitle(job.data)}>
              <span>Cache Hit Rate</span>
              <strong>{valueText(job.data.cache_input_rate, 'percent')}</strong>
              <small>
                {valueText(job.data.cache_reporting_trials)}/{valueText(job.data.cache_total_trials)} trials report usage
              </small>
            </div>
          </div>
        )}

        {job.data && !taskName && (
          <>
            <dl className="harbor-progress" aria-label="Job progress">
              {[
                ['Running', job.data.result?.stats?.n_running_trials],
                ['Pending', job.data.result?.stats?.n_pending_trials],
                ['Cancelled', job.data.result?.stats?.n_cancelled_trials],
                ['Retries', job.data.result?.stats?.n_retries],
              ].map(([label, value]) => (
                <div key={String(label)}>
                  <dt>{label}</dt>
                  <dd>{value ?? '—'}</dd>
                </div>
              ))}
            </dl>
            <JobEvaluations evals={job.data.result?.stats?.evals} />
          </>
        )}

        {jobId && !taskName && (
          <nav className="harbor-tabs" aria-label="Job views">
            {[
              ['results', 'Results'],
              ['trials', 'Trials'],
              ['config', 'Config'],
            ].map(([value, label]) => (
              <a
                key={value}
                href={`/?job=${encodeURIComponent(jobId)}&tab=${value}`}
                aria-current={tab === value ? 'page' : undefined}
                onClick={(e) => {
                  e.preventDefault()
                  change(new URLSearchParams({ job: jobId, tab: value }))
                }}
              >
                {label}
              </a>
            ))}
          </nav>
        )}

        {error && (
          <div className="harbor-error" role="alert">
            {error}
          </div>
        )}

        {tab === 'config' ? (
          <section className="harbor-config">
            <h2>Job config</h2>
            <pre>{JSON.stringify(job.data?.config, null, 2)}</pre>
            <h2>Job result</h2>
            <pre>{JSON.stringify(job.data?.result, null, 2)}</pre>
          </section>
        ) : (
          <>
            <form
              key={query.toString()}
              className="harbor-toolbar"
              onSubmit={(event) => {
                event.preventDefault()
                const form = new FormData(event.currentTarget)
                const next = new URLSearchParams(query)
                for (const key of ['q', 'agent', 'provider', 'model', 'task', 'date', 'column']) {
                  if (taskName && !['q', 'column'].includes(key)) continue
                  next.delete(key)
                  for (const value of form.getAll(key)) {
                    if (String(value)) next.append(key, String(value))
                  }
                }
                if (!next.has('column')) next.set('column', '')
                next.set('page', '1')
                change(next)
              }}
            >
              <label className="harbor-search">
                <Search size={15} />
                <input
                  name="q"
                  aria-label={`Search ${view}`}
                  placeholder={`Search for ${view}...`}
                  defaultValue={query.get('q') ?? ''}
                />
              </label>
              <div className="harbor-filter-bar">
                {!taskName &&
                  filterDefinitions.map(([name, category, label]) => (
                    <MultiSelect
                      key={name}
                      name={name}
                      label={label}
                      options={(filters.data?.[category] ?? []).map((option) => ({
                        value: JSON.stringify(option.value),
                        label: option.label ?? option.value ?? '—',
                        count: option.count,
                      }))}
                      selected={query.getAll(name)}
                    />
                  ))}
                {!jobId && (
                  <MultiSelect
                    name="date"
                    label="All time"
                    options={DATE_OPTIONS}
                    selected={query.getAll('date')}
                  />
                )}
                <MultiSelect
                  name="column"
                  label="Columns"
                  options={allColumns.slice(1).map((column) => ({
                    value: column.key,
                    label: column.title,
                  }))}
                  selected={visible.filter((key) => key !== allColumns[0].key)}
                />
                <button type="submit" className="harbor-apply">
                  Apply
                </button>
                <a
                  className="harbor-clear"
                  href={jobId ? `/?job=${encodeURIComponent(jobId)}&tab=${tab}` : '/'}
                  onClick={(e) => {
                    e.preventDefault()
                    change(jobId ? new URLSearchParams({ job: jobId, tab }) : new URLSearchParams())
                  }}
                >
                  Reset
                </a>
              </div>
            </form>

            <div className="harbor-table-scroll" aria-busy={!records.data && !records.error}>
              <table className="harbor-table">
                <thead>
                  <tr>
                    {columns.map((column) => (
                      <th
                        key={column.key}
                        aria-sort={
                          sortBy === column.key
                            ? sortOrder === 'desc'
                              ? 'descending'
                              : 'ascending'
                            : undefined
                        }
                      >
                        {column.sortable === false ? (
                          column.title
                        ) : (
                          <button onClick={() => sort(column.key)}>
                            {column.title}
                            {sortBy === column.key ? (
                              sortOrder === 'desc' ? (
                                <ArrowDown size={12} />
                              ) : (
                                <ArrowUp size={12} />
                              )
                            ) : null}
                          </button>
                        )}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {records.data?.items.map((row) => {
                    const url = rowUrl(row)
                    const key =
                      'trial_id' in row
                        ? row.trial_id
                        : 'job_id' in row
                          ? row.job_id
                          : JSON.stringify([
                              row.task_name,
                              row.source,
                              row.agent_name,
                              row.model_provider,
                              row.model_name,
                            ])
                    return (
                      <tr
                        key={key}
                        onClick={(event) => {
                          if ((event.target as Element).closest('a')) return
                          if (url.startsWith('/trials/')) navigate(url)
                          else change(new URLSearchParams(url.split('?')[1] ?? ''))
                        }}
                      >
                        {columns.map((column, index) => {
                          if (column.key === 'status' && 'job_id' in row && !('trial_id' in row)) {
                            return (
                              <td key={column.key}>
                                <JobStatus status={(row as Job).status} />
                              </td>
                            )
                          }
                          if (
                            column.key === 'n_total_trials' &&
                            'job_id' in row &&
                            !('trial_id' in row)
                          ) {
                            const j = row as Job
                            return (
                              <td key={column.key}>
                                {valueText(j.n_completed_trials)}/{valueText(j.n_total_trials)}
                              </td>
                            )
                          }
                          if (
                            column.key === 'result_score' &&
                            'job_id' in row &&
                            !('trial_id' in row)
                          ) {
                            const metrics = (row as Job).result_metrics ?? []
                            const fmt = (v: unknown) =>
                              typeof v === 'number' ? v.toFixed(2) : valueText(v)
                            const first = metrics[0]
                            return (
                              <td
                                key={column.key}
                                title={metrics
                                  .map((entry) => `${entry.group}: ${entry.metric}=${fmt(entry.value)}`)
                                  .join('\n')}
                              >
                                {first ? (
                                  <>
                                    {fmt(first.value)}
                                    {metrics.length > 1 && (
                                      <span className="harbor-result-more">
                                        {' '}
                                        +{metrics.length - 1} more
                                      </span>
                                    )}
                                  </>
                                ) : (
                                  '—'
                                )}
                              </td>
                            )
                          }
                          const text =
                            column.key === 'reward' && 'trial_id' in row && row.exception_type
                              ? row.exception_type
                              : valueText(Reflect.get(row, column.key), column.format)
                          return (
                            <td
                              key={column.key}
                              title={column.key === 'cache_input_rate' ? cacheUsageTitle(row) : text}
                            >
                              {index === 0 ? (
                                <a
                                  href={url}
                                  onClick={(e) => {
                                    e.preventDefault()
                                    if (url.startsWith('/trials/')) navigate(url)
                                    else change(new URLSearchParams(url.split('?')[1] ?? ''))
                                  }}
                                >
                                  {text}
                                </a>
                              ) : (
                                text
                              )}
                            </td>
                          )
                        })}
                      </tr>
                    )
                  })}
                  {!records.data?.items.length && (
                    <tr>
                      <td colSpan={columns.length} className="harbor-empty">
                        {records.error
                          ? 'Unable to load results.'
                          : !records.data
                            ? `Loading ${view}…`
                            : `No ${view} found.`}
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>

            <footer className="harbor-pagination">
              <span>
                {records.data ? `${records.data.total.toLocaleString()} ${view}` : 'Loading…'}
              </span>
              <label>
                Rows per page
                <select
                  value={pageSize}
                  onChange={(event) => {
                    const next = new URLSearchParams(query)
                    next.set('page_size', event.target.value)
                    next.set('page', '1')
                    change(next)
                  }}
                >
                  {[25, 50, 100].map((size) => (
                    <option key={size}>{size}</option>
                  ))}
                </select>
              </label>
              <span>
                Page {page} of {Math.max(1, records.data?.total_pages ?? 1)}
              </span>
              <button
                aria-label="Previous page"
                disabled={page <= 1 || !records.data}
                onClick={() => paginate(page - 1)}
              >
                <ChevronLeft size={15} />
              </button>
              <button
                aria-label="Next page"
                disabled={!records.data || page >= records.data.total_pages}
                onClick={() => paginate(page + 1)}
              >
                <ChevronRight size={15} />
              </button>
            </footer>
          </>
        )}
      </main>
    </div>
  )
}
