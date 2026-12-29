export interface CaseCountLike {
  total_cases?: number
  passed_cases?: number
  failed_cases?: number
  error_cases?: number
  skipped_cases?: number
}

/**
 * 纯用例通过率（%）：passed / (total - skipped)，保留 1 位小数。
 * 非全通过时上限封顶为 99.9%，避免大批量用例四舍五入后被误读为 100.0%。
 * 无有效用例（total - skipped <= 0）时返回 null。
 */
export function computeCasePassRate(counts?: CaseCountLike | null): number | null {
  if (!counts) return null
  const total = Number(counts.total_cases || 0)
  const passed = Number(counts.passed_cases || 0)
  const skipped = Number(counts.skipped_cases || 0)
  const eligible = Math.max(0, total - skipped)
  if (eligible <= 0) return null
  const raw = Math.round((passed / eligible) * 1000) / 10
  if (passed < eligible) {
    return Math.min(99.9, Math.max(0, raw))
  }
  return Math.min(100, Math.max(0, raw))
}

export function formatCasePassRate(rate: number | null | undefined): string {
  if (rate === null || rate === undefined || !Number.isFinite(rate)) return '-'
  return `${rate.toFixed(1)}%`
}

export function resolveCasePassRateLabel(counts?: CaseCountLike | null): string {
  return formatCasePassRate(computeCasePassRate(counts))
}

/**
 * 判断任务是否属于执行层面的异常/中止（区分于正常完结但含失败用例的 completed 任务）。
 */
export function isTaskExecutionFailed(task?: {
  status?: string
  result?: string
  total_cases?: number
} | null): boolean {
  if (!task) return false
  const st = (task.status || '').toLowerCase()
  const res = (task.result || '').toLowerCase()
  if (st === 'failed' || st === 'error' || st === 'timeout') return true
  return Number(task.total_cases || 0) <= 0 && (res === 'failed' || res === 'error')
}
