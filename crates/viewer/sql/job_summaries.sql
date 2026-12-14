job_trial_stats AS (
    SELECT job_id,
        count(*) AS n_trials,
        min(started_at_ts) AS started_at_ts,
        CASE WHEN count(finished_at_ts) = count(*) THEN max(finished_at_ts) END AS finished_at_ts,
        CASE WHEN count(cost_usd) = count(*) THEN sum(cost_usd) END AS cost_usd,
        CASE WHEN count(total_input_tokens) = count(*) THEN sum(total_input_tokens) END AS n_input,
        CASE WHEN count(cached_input_tokens) = count(*) THEN sum(cached_input_tokens) END AS n_cache,
        CASE WHEN count(output_tokens) = count(*) THEN sum(output_tokens) END AS n_output,
        sum(cached_input_tokens) FILTER (WHERE cached_input_tokens BETWEEN 0 AND total_input_tokens)
            / nullif(sum(total_input_tokens) FILTER (WHERE cached_input_tokens BETWEEN 0 AND total_input_tokens), 0) AS cache_input_rate,
        count(*) FILTER (WHERE cached_input_tokens BETWEEN 0 AND total_input_tokens) AS cache_reporting_trials,
        count(*) AS cache_total_trials,
        coalesce(list_sort(list_distinct(list(agent_name) FILTER (WHERE agent_name IS NOT NULL))), []) AS agents,
        coalesce(list_sort(list_distinct(list(model_provider) FILTER (WHERE model_provider IS NOT NULL))), []) AS providers,
        coalesce(list_sort(list_distinct(list(model_name) FILTER (WHERE model_name IS NOT NULL))), []) AS models
    FROM trial_base
    GROUP BY job_id
),
job_base AS (
    SELECT
        CAST(j.job_id AS VARCHAR) AS job_id,
        j.job_name,
        j.source_uri,
        CASE WHEN j.config IS NULL OR j.result IS NULL THEN 'partial' ELSE 'complete' END AS metadata_status,
        CASE
            WHEN j.result IS NULL THEN 'unknown'
            WHEN j.result.finished_at IS NOT NULL OR
                 (j.result.n_total_trials > 0 AND j.result.stats.n_completed_trials >= j.result.n_total_trials)
            THEN CASE
                WHEN j.result.stats.n_cancelled_trials > 0 THEN 'cancelled'
                WHEN j.result.stats.n_errored_trials > 0 THEN 'failed'
                WHEN j.result.stats.n_errored_trials = 0 AND j.result.stats.n_cancelled_trials = 0 THEN 'completed'
                ELSE 'unknown'
            END
            WHEN j.result.stats.n_running_trials > 0 THEN 'running'
            WHEN j.result.stats.n_running_trials = 0 AND j.result.stats.n_pending_trials > 0 THEN 'pending'
            ELSE 'unknown'
        END AS status,
        coalesce(j.result.started_at, ts.started_at_ts) AS started_at_ts,
        coalesce(j.result.finished_at, ts.finished_at_ts) AS finished_at_ts,
        CAST(coalesce(j.result.started_at, ts.started_at_ts) AS VARCHAR) AS started_at,
        CAST(coalesce(j.result.finished_at, ts.finished_at_ts) AS VARCHAR) AS finished_at,
        date_diff('microsecond',
            coalesce(j.result.started_at, ts.started_at_ts),
            coalesce(j.result.finished_at, ts.finished_at_ts)) / 1000.0 AS duration_ms,
        CAST(coalesce(j.result.n_total_trials, coalesce(ts.n_trials, 0)) AS BIGINT) AS n_total_trials,
        CAST(j.result.stats.n_completed_trials AS BIGINT) AS n_completed_trials,
        CAST(j.result.stats.n_errored_trials AS BIGINT) AS n_errored_trials,
        CAST(coalesce(ts.n_trials, 0) AS BIGINT) AS n_trials,
        CAST(coalesce(j.result.stats.cost_usd, ts.cost_usd) AS DOUBLE) AS cost_usd,
        CASE WHEN coalesce(j.result.stats.n_input_tokens, ts.n_input) IS NOT NULL
             THEN CAST(greatest(0, coalesce(j.result.stats.n_input_tokens, ts.n_input) - coalesce(coalesce(j.result.stats.n_cache_tokens, ts.n_cache), 0)) AS BIGINT)
        END AS total_input_tokens,
        CAST(coalesce(j.result.stats.n_cache_tokens, ts.n_cache) AS BIGINT) AS total_cached_input_tokens,
        CAST(coalesce(j.result.stats.n_output_tokens, ts.n_output) AS BIGINT) AS total_output_tokens,
        ts.cache_input_rate,
        CAST(coalesce(ts.cache_reporting_trials, 0) AS BIGINT) AS cache_reporting_trials,
        CAST(coalesce(ts.cache_total_trials, 0) AS BIGINT) AS cache_total_trials,
        j.config.environment.type AS environment_type,
        coalesce(nullif(list_sort(list_distinct(list_transform(j.config.agents, lambda a: a.name))), []), coalesce(ts.agents, [])) AS agents,
        coalesce(nullif(list_sort(list_distinct(list_transform(j.config.agents, lambda a:
            CASE WHEN strpos(a.model_name, '/') > 0 THEN split_part(a.model_name, '/', 1) END
        ))), []), coalesce(ts.providers, [])) AS providers,
        coalesce(nullif(list_sort(list_distinct(list_transform(j.config.agents, lambda a:
            regexp_replace(a.model_name, '^[^/]*/', '')
        ))), []), coalesce(ts.models, [])) AS models,
        coalesce(list_sort(list_distinct(list_concat(
            coalesce(list_transform(j.config.datasets, lambda d: CASE WHEN d.path IS NOT NULL
                THEN coalesce(nullif(regexp_extract(rtrim(d.path, '/'), '[^/]+$'), ''), d.path)
                ELSE d.name END), []),
            coalesce(list_transform(j.config.tasks, lambda t: coalesce(t.name,
                nullif(regexp_extract(rtrim(t.path, '/'), '[^/]+$'), ''), t.path)), [])
        ))), []) AS datasets,
        to_json(j.result.stats.evals) AS evals_json
    FROM {{jobs_table}} j
    LEFT JOIN job_trial_stats ts ON ts.job_id = CAST(j.job_id AS VARCHAR)
)
