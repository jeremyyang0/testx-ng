import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  computeCasePassRate,
  formatCasePassRate,
  isTaskExecutionFailed,
  resolveCasePassRateLabel,
} from './pass-rate.ts'

describe('execution/pass-rate', () => {
  it('computes pure case pass rate excluding skipped cases and capping partial runs at 99.9%', () => {
    assert.equal(computeCasePassRate({ total_cases: 0, passed_cases: 0, skipped_cases: 0 }), null)
    assert.equal(computeCasePassRate({ total_cases: 5, passed_cases: 0, skipped_cases: 5 }), null)
    assert.equal(computeCasePassRate({ total_cases: 10, passed_cases: 10, skipped_cases: 0 }), 100)
    assert.equal(computeCasePassRate({ total_cases: 10, passed_cases: 8, skipped_cases: 2 }), 100)
    assert.equal(computeCasePassRate({ total_cases: 4, passed_cases: 3, skipped_cases: 0 }), 75)
    assert.equal(computeCasePassRate({ total_cases: 10000, passed_cases: 9999, skipped_cases: 0 }), 99.9)
    assert.equal(formatCasePassRate(null), '-')
    assert.equal(formatCasePassRate(98.5), '98.5%')
    assert.equal(resolveCasePassRateLabel({ total_cases: 200, passed_cases: 197, skipped_cases: 0 }), '98.5%')
  })

  it('distinguishes execution failure from completed case tasks with failed cases', () => {
    assert.equal(
      isTaskExecutionFailed({ status: 'completed', result: 'completed', total_cases: 100 }),
      false,
    )
    assert.equal(
      isTaskExecutionFailed({ status: 'completed', result: 'failed', total_cases: 100 }),
      false,
    )
    assert.equal(
      isTaskExecutionFailed({ status: 'completed', result: 'failed', total_cases: 0 }),
      true,
    )
    assert.equal(
      isTaskExecutionFailed({ status: 'error', result: 'error', total_cases: 50 }),
      true,
    )
    assert.equal(
      isTaskExecutionFailed({ status: 'timeout', result: 'error', total_cases: 50 }),
      true,
    )
  })
})
