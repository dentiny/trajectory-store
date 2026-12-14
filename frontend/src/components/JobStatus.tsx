const STATUSES: Record<string, { label: string; description: string }> = {
  running: { label: 'Running', description: 'The imported result reports running trials.' },
  pending: { label: 'Pending', description: 'The imported result reports pending trials and no running trials.' },
  completed: { label: 'Completed', description: 'The job ended or all trials finished, with no reported errors or cancellations.' },
  failed: { label: 'Failed', description: 'The job ended or all trials finished, with reported trial errors.' },
  cancelled: { label: 'Cancelled', description: 'The job ended or all trials finished, with reported trial cancellations.' },
  unknown: { label: 'Unknown', description: 'The imported job result does not contain enough information to determine status.' },
}

export function JobStatus({ status }: { status?: string }) {
  const key = status && Object.hasOwn(STATUSES, status) ? status : 'unknown'
  const { label, description } = STATUSES[key]
  return (
    <span className={`harbor-status harbor-status-${key}`} title={description}>
      {label}
    </span>
  )
}
