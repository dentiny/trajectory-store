export type AppInfo = {
  mode: 'demo' | 'quack'
  catalog: string
  schema: string
  endpoint: string | null
}

export type ResultMetric = {
  group: string
  metric: string
  value: unknown
}

export type JobEval = {
  metrics: (Record<string, unknown> | null)[] | null
} | null

export type Job = {
  job_id: string
  job_name: string
  status?: string
  metadata_status?: string
  source_uri?: string | null
  datasets?: string[]
  agents?: string[]
  providers?: string[]
  models?: string[]
  result_metrics?: ResultMetric[] | null
  n_total_trials?: number | null
  n_completed_trials?: number | null
  n_errored_trials?: number | null
  total_input_tokens?: number | null
  total_cached_input_tokens?: number | null
  cache_input_rate?: number | null
  cache_reporting_trials?: number | null
  cache_total_trials?: number | null
  total_output_tokens?: number | null
  cost_usd?: number | null
  started_at?: string | null
  finished_at?: string | null
  duration_ms?: number | null
  environment_type?: string | null
}

export type JobDetail = Job & {
  n_trials: number
  config: unknown
  result: {
    started_at?: string | null
    finished_at?: string | null
    n_total_trials?: number | null
    stats?: {
      n_completed_trials?: number | null
      n_errored_trials?: number | null
      n_running_trials?: number | null
      n_pending_trials?: number | null
      n_cancelled_trials?: number | null
      n_retries?: number | null
      cost_usd?: number | null
      evals?: Record<string, JobEval> | null
    } | null
  } | null
}

export type Task = {
  task_name: string | null
  source: string | null
  agent_name: string | null
  model_provider: string | null
  model_name: string | null
  n_trials: number
  n_completed?: number | null
  n_errors?: number | null
  avg_reward?: number | null
  avg_duration_ms?: number | null
  avg_input_tokens?: number | null
  avg_cached_input_tokens?: number | null
  cache_input_rate?: number | null
  cache_reporting_trials?: number | null
  avg_output_tokens?: number | null
  avg_cost_usd?: number | null
  exception_types?: string[]
}

export type Trial = {
  trial_id: string
  job_id: string
  job_name: string
  trial_name: string
  task_name: string | null
  source: string | null
  agent_name: string | null
  model_provider: string | null
  model_name: string | null
  metadata_status: string
  reward: number | null
  duration_ms: number | null
  started_at: string | null
  finished_at: string | null
  input_tokens: number | null
  cached_input_tokens: number | null
  cache_input_rate: number | null
  output_tokens: number | null
  cost_usd: number | null
  exception_type: string | null
  dataset_uri: string
  source_uri: string | null
}

export type Row = Job | Task | Trial

export type Page<T = Row> = {
  items: T[]
  total: number
  total_pages: number
}

export type FilterOption = {
  value: string | null
  label?: string | null
  count?: number | null
}

export type Filters = Record<string, FilterOption[]>

export type TrajectoryStep = Record<string, unknown> & {
  step_id?: number | string
  source: string
  timestamp?: string
  model_name?: string
  reasoning_content?: string
  message: unknown
  tool_calls?: Array<Record<string, unknown>>
  observation?: {
    results?: Array<Record<string, unknown>>
  }
  metrics?: Record<string, unknown>
}

export type AtifTrajectoryResponse = {
  trial: Trial
  prev_trial_id: string | null
  next_trial_id: string | null
  trial_index: number
  total_job_trials: number
  document: Record<string, unknown>
  row_address: string
  steps_field_id: number
  steps: TrajectoryStep[]
}
