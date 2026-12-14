SELECT
    task_name, source, agent_name, model_provider, model_name,
    CAST(count(*) AS BIGINT) AS n_trials,
    CAST(CASE WHEN bool_and(metadata_status = 'complete') THEN count(finished_at_ts) END AS BIGINT) AS n_completed,
    CAST(CASE WHEN count(has_error) = count(*) THEN count(*) FILTER (WHERE has_error) END AS BIGINT) AS n_errors,
    coalesce(list_sort(list(DISTINCT exception_type) FILTER (WHERE exception_type IS NOT NULL)), []) AS exception_types,
    CASE WHEN count(finished_at_ts) = count(*) AND count(reward) = count(*) THEN avg(reward)
         WHEN bool_and(metadata_status = 'complete') AND count(finished_at_ts) = count(*)
         THEN avg(coalesce(reward, 0)) END AS avg_reward,
    avg(duration_ms) AS avg_duration_ms,
    avg(input_tokens) AS avg_input_tokens,
    avg(cached_input_tokens) AS avg_cached_input_tokens,
    sum(cached_input_tokens) FILTER (WHERE cached_input_tokens BETWEEN 0 AND total_input_tokens)
        / nullif(sum(total_input_tokens) FILTER (WHERE cached_input_tokens BETWEEN 0 AND total_input_tokens), 0) AS cache_input_rate,
    CAST(count(*) FILTER (WHERE cached_input_tokens BETWEEN 0 AND total_input_tokens) AS BIGINT) AS cache_reporting_trials,
    avg(output_tokens) AS avg_output_tokens,
    avg(cost_usd) AS avg_cost_usd
FROM selected_trials
GROUP BY task_name, source, agent_name, model_provider, model_name
