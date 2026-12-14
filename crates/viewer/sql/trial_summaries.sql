trial_contexts AS (
    SELECT t.*,
        CASE WHEN t.result.agent_result IS NOT NULL
            THEN [t.result.agent_result]
            ELSE list_transform(t.result.step_results, lambda s: s.agent_result)
        END AS contexts
    FROM {{trials_table}} t
),
trial_totals AS (
    SELECT t.*,
        coalesce(list_sum(list_transform(contexts, lambda c: c.n_input_tokens)), t.trajectory.n_input_tokens) AS n_input,
        coalesce(list_sum(list_transform(contexts, lambda c: c.n_cache_tokens)), t.trajectory.n_cache_tokens) AS n_cache,
        coalesce(list_sum(list_transform(contexts, lambda c: c.n_output_tokens)), t.trajectory.n_output_tokens) AS n_output,
        coalesce(list_sum(list_transform(contexts, lambda c: c.cost_usd)), t.trajectory.cost_usd) AS cost
    FROM trial_contexts t
),
trial_base AS (
    SELECT
        CAST(t.trial_id AS VARCHAR) AS trial_id,
        CAST(t.job_id AS VARCHAR) AS job_id,
        j.job_name,
        t.trial_name,
        t.source_uri,
        t.dataset_uri,
        CASE WHEN t.config IS NULL OR t.result IS NULL THEN 'partial' ELSE 'complete' END AS metadata_status,
        t.result.task_name AS task_name,
        t.result.source AS source,
        coalesce(t.result.agent_info.name, t.config.agent.name, t.trajectory.agent_name) AS agent_name,
        coalesce(t.result.agent_info.model_info.provider, t.trajectory.model_provider) AS model_provider,
        coalesce(t.result.agent_info.model_info.name, t.trajectory.model_name) AS model_name,
        coalesce(t.result.started_at, t.trajectory.started_at) AS started_at_ts,
        coalesce(t.result.finished_at, t.trajectory.finished_at) AS finished_at_ts,
        CAST(coalesce(t.result.started_at, t.trajectory.started_at) AS VARCHAR) AS started_at,
        CAST(coalesce(t.result.finished_at, t.trajectory.finished_at) AS VARCHAR) AS finished_at,
        date_diff('microsecond',
            coalesce(t.result.started_at, t.trajectory.started_at),
            coalesce(t.result.finished_at, t.trajectory.finished_at)) / 1000.0 AS duration_ms,
        CASE WHEN isfinite(try_cast(t.result.verifier_result.rewards['reward'] AS DOUBLE))
             THEN try_cast(t.result.verifier_result.rewards['reward'] AS DOUBLE) END AS reward,
        t.result.exception_info.exception_type AS exception_type,
        CASE WHEN t.result IS NULL THEN NULL ELSE t.result.exception_info IS NOT NULL END AS has_error,
        CASE WHEN t.n_input IS NOT NULL
             THEN CAST(greatest(0, t.n_input - coalesce(t.n_cache, 0)) AS BIGINT) END AS input_tokens,
        CAST(t.n_cache AS BIGINT) AS cached_input_tokens,
        CAST(t.n_output AS BIGINT) AS output_tokens,
        CAST(t.n_input AS BIGINT) AS total_input_tokens,
        CASE WHEN t.n_cache BETWEEN 0 AND t.n_input AND t.n_input > 0
             THEN CAST(t.n_cache AS DOUBLE) / CAST(t.n_input AS DOUBLE) END AS cache_input_rate,
        CAST(t.cost AS DOUBLE) AS cost_usd
    FROM trial_totals t
    JOIN {{jobs_table}} j ON j.job_id = t.job_id
)
