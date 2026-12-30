import test from 'node:test'
import assert from 'node:assert/strict'
import type { UsageDailyPoint, UsageUserStat } from './types.ts'
import {
  buildCalendarWeeks,
  buildMonthCalendar30,
  classifyMemberActivity,
  computePeakDay,
  formatCompactTokens,
  formatUsdCost,
  parseIsoDateParts,
  quantizeHeatLevel,
  sortMemberStats,
} from './usage-heatmap-utils.ts'

function makeDailyRange(startIso: string, count: number): UsageDailyPoint[] {
  const [y, m, d] = startIso.split('-').map(Number)
  const base = Date.UTC(y, m - 1, d)
  return Array.from({ length: count }, (_, idx) => {
    const dt = new Date(base + idx * 86_400_000)
    const yyyy = dt.getUTCFullYear()
    const mm = String(dt.getUTCMonth() + 1).padStart(2, '0')
    const dd = String(dt.getUTCDate()).padStart(2, '0')
    return {
      date: `${yyyy}-${mm}-${dd}`,
      requests: idx % 3 === 0 ? idx + 1 : 0,
      error_requests: 0,
      input_tokens: idx * 1000,
      output_tokens: idx * 300,
      cached_tokens: idx * 200,
      total_tokens: idx * 1300,
      cost_usd: idx * 0.01,
      active_users: idx % 2 === 0 ? 2 : 0,
      top_model: 'Claude Sonnet',
    }
  })
}

test('formatCompactTokens and formatUsdCost handle edge ranges', () => {
  assert.equal(formatCompactTokens(0), '0')
  assert.equal(formatCompactTokens(850), '850')
  assert.equal(formatCompactTokens(1540), '1.5K')
  assert.equal(formatCompactTokens(428_000), '428K')
  assert.equal(formatCompactTokens(2_450_000), '2.45M')
  assert.equal(formatCompactTokens(14_200_000), '14.2M')

  assert.equal(formatUsdCost(0), '$0.00')
  assert.equal(formatUsdCost(0.0025), '$0.0025')
  assert.equal(formatUsdCost(1.234), '$1.23')
  assert.equal(formatUsdCost(142.8), '$142.8')
})

test('quantizeHeatLevel maps 0..max monotonically to levels 0..4', () => {
  assert.equal(quantizeHeatLevel(0, 100), 0)
  assert.equal(quantizeHeatLevel(-5, 100), 0)
  assert.equal(quantizeHeatLevel(5, 100), 1)
  assert.equal(quantizeHeatLevel(25, 100), 2)
  assert.equal(quantizeHeatLevel(50, 100), 3)
  assert.equal(quantizeHeatLevel(100, 100), 4)
})

test('parseIsoDateParts returns Mon=0..Sun=6 independent of host timezone', () => {
  // 2026-06-15 is Monday; 2026-06-21 is Sunday
  assert.deepEqual(parseIsoDateParts('2026-06-15'), {
    year: 2026,
    month: 6,
    day: 15,
    weekdayMon0: 0,
  })
  assert.deepEqual(parseIsoDateParts('2026-06-21'), {
    year: 2026,
    month: 6,
    day: 21,
    weekdayMon0: 6,
  })
})

test('buildCalendarWeeks aligns 90-day and 180-day windows to 7-row week columns', () => {
  const daily90 = makeDailyRange('2026-03-18', 90) // Wednesday
  const res90 = buildCalendarWeeks(daily90)
  assert.equal(res90.weeks.length, 14)
  for (const w of res90.weeks) {
    assert.equal(w.length, 7)
  }
  // 2026-03-18 is Wednesday -> index 2; Mon(0) & Tue(1) must be null
  assert.equal(res90.weeks[0][0], null)
  assert.equal(res90.weeks[0][1], null)
  assert.equal(res90.weeks[0][2]?.date, '2026-03-18')
  const nonNullCount = res90.weeks.flat().filter(Boolean).length
  assert.equal(nonNullCount, 90)
  assert.ok(res90.monthLabels.length >= 3)

  const daily180 = makeDailyRange('2025-12-18', 180)
  const res180 = buildCalendarWeeks(daily180)
  assert.equal(res180.weeks.flat().filter(Boolean).length, 180)
  assert.ok(res180.weeks.length >= 26 && res180.weeks.length <= 27)
})

test('buildMonthCalendar30 pads start/end to exact 7-column grid', () => {
  const daily30 = makeDailyRange('2026-05-17', 30) // Sunday (weekdayMon0 = 6)
  const cells = buildMonthCalendar30(daily30)
  assert.equal(cells.length % 7, 0)
  assert.equal(cells[5], null)
  assert.equal(cells[6]?.date, '2026-05-17')
  assert.equal(cells.filter(Boolean).length, 30)
})

test('computePeakDay and sortMemberStats order accurately', () => {
  const daily = makeDailyRange('2026-06-01', 10)
  const peak = computePeakDay(daily, 'tokens')
  assert.equal(peak?.date, '2026-06-10')

  const users: UsageUserStat[] = [
    {
      user_id: 'u1',
      username: 'alice',
      requests: 50,
      error_requests: 0,
      sessions: 5,
      input_tokens: 100,
      output_tokens: 100,
      cached_tokens: 0,
      total_tokens: 200,
      cost_usd: 0.5,
      active_days: 12,
      recent_14d: [],
    },
    {
      user_id: 'u2',
      username: 'bob',
      requests: 20,
      error_requests: 0,
      sessions: 2,
      input_tokens: 900,
      output_tokens: 100,
      cached_tokens: 0,
      total_tokens: 1000,
      cost_usd: 0.2,
      active_days: 4,
      recent_14d: [],
    },
  ]
  assert.equal(sortMemberStats(users, 'tokens')[0].user_id, 'u2')
  assert.equal(sortMemberStats(users, 'requests')[0].user_id, 'u1')
  assert.equal(sortMemberStats(users, 'active_days')[0].user_id, 'u1')
  assert.equal(sortMemberStats(users, 'cost')[0].user_id, 'u1')
})

test('classifyMemberActivity distinguishes today, yesterday, and older activity in UTC+8', () => {
  // 2026-06-15 18:00 +08:00 == 2026-06-15T10:00:00Z
  const nowMs = Date.parse('2026-06-15T10:00:00Z')
  assert.equal(classifyMemberActivity('2026-06-15T09:45:00Z', nowMs).label, '刚刚活跃')
  assert.equal(classifyMemberActivity('2026-06-15T02:00:00Z', nowMs).label, '今日活跃')
  assert.equal(classifyMemberActivity('2026-06-14T14:00:00Z', nowMs).label, '昨日活跃')
  assert.equal(classifyMemberActivity('2026-06-10T04:00:00Z', nowMs).label, '5 天前')
  assert.equal(classifyMemberActivity(null, nowMs).label, '暂无记录')
})
