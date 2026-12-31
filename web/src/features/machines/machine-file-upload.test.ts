import test from 'node:test'
import assert from 'node:assert/strict'
import {
  CHUNKED_UPLOAD_THRESHOLD_BYTES,
  computeUploadProgress,
  formatUploadEta,
  formatUploadSpeed,
  parseConflictExpectedOffset,
  parseResponseError,
  shouldUseChunkedUpload,
} from './machine-file-upload.ts'

test('shouldUseChunkedUpload enables chunking strictly above threshold', () => {
  assert.equal(shouldUseChunkedUpload(0), false)
  assert.equal(shouldUseChunkedUpload(CHUNKED_UPLOAD_THRESHOLD_BYTES), false)
  assert.equal(shouldUseChunkedUpload(CHUNKED_UPLOAD_THRESHOLD_BYTES + 1), true)
  assert.equal(shouldUseChunkedUpload(1024 * 1024 * 1024), true)
})

test('computeUploadProgress caps uploading phase at 99.9% and reports 100% on finalizing', () => {
  const half = computeUploadProgress(500 * 1024 * 1024, 1000 * 1024 * 1024, 50 * 1024 * 1024, 'uploading')
  assert.equal(half.percent, 50)
  assert.equal(half.etaSeconds, 10)

  const nearEnd = computeUploadProgress(1000, 1000, 500, 'uploading')
  assert.equal(nearEnd.percent, 99.9)

  const fin = computeUploadProgress(1000, 1000, 0, 'finalizing')
  assert.equal(fin.percent, 100)
  assert.equal(fin.etaSeconds, 0)
})

test('formatUploadSpeed and formatUploadEta render readable human units', () => {
  assert.equal(formatUploadSpeed(0), '计算中...')
  assert.equal(formatUploadSpeed(512), '512 B/s')
  assert.equal(formatUploadSpeed(256 * 1024), '256 KB/s')
  assert.equal(formatUploadSpeed(42.5 * 1024 * 1024), '42.5 MB/s')

  assert.equal(formatUploadEta(null), '')
  assert.equal(formatUploadEta(18), '剩余 18 秒')
  assert.equal(formatUploadEta(135), '剩余 2 分 15 秒')
  assert.equal(formatUploadEta(3720), '剩余 1 小时 2 分')
})

test('parseResponseError extracts JSON detail and provides clear Chinese fallbacks', () => {
  assert.equal(
    parseResponseError(400, JSON.stringify({ ok: false, detail: '目标目录不可写' })),
    '目标目录不可写',
  )
  assert.equal(
    parseResponseError(409, JSON.stringify({ ok: false, message: '分片偏移不一致：期望 33554432，收到 16777216' })),
    '分片偏移不一致：期望 33554432，收到 16777216',
  )
  assert.match(parseResponseError(413, ''), /体积超出/)
  assert.match(parseResponseError(0, ''), /网络连接中断/)
})

test('parseConflictExpectedOffset extracts server expected offset on 409 retry', () => {
  assert.equal(
    parseConflictExpectedOffset(
      JSON.stringify({ ok: false, message: '分片偏移不一致：期望 33554432，收到 16777216' }),
    ),
    33554432,
  )
  assert.equal(parseConflictExpectedOffset('unrelated error'), null)
})
