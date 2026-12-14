import type { JobEval } from '../types'

function metricText(value: unknown): string {
  if (value == null) return '—'
  if (typeof value === 'number') return value.toFixed(2)
  return typeof value === 'string' ? value : JSON.stringify(value)
}

export function JobEvaluations({ evals }: { evals: Record<string, JobEval> | null | undefined }) {
  const groups = Object.entries(evals ?? {})
    .map(([name, evaluation]) => ({
      name,
      metrics: (evaluation?.metrics ?? []).flatMap((metric) => Object.entries(metric ?? {})),
    }))
    .filter((group) => group.metrics.length > 0)

  if (!groups.length) return null

  return (
    <section className="harbor-evaluations" aria-label="Evaluation results">
      {groups.map((group) => (
        <div key={group.name}>
          <h2 title={group.name}>{group.name.split('__').join(' / ')}</h2>
          <dl>
            {group.metrics.map(([name, value], index) => (
              <div key={`${index}:${name}`}>
                <dt>{name}</dt>
                <dd>{metricText(value)}</dd>
              </div>
            ))}
          </dl>
        </div>
      ))}
    </section>
  )
}
