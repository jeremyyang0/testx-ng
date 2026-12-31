export const CHUNKED_UPLOAD_THRESHOLD_BYTES = 8 * 1024 * 1024 // 8 MiB
export const DEFAULT_CHUNK_SIZE_BYTES = 16 * 1024 * 1024 // 16 MiB
export const LEGACY_AGENT_MAX_UPLOAD_BYTES = 250 * 1024 * 1024 // 250 MiB（旧版 pzagent <= 1.5.5 限制 256 MiB）
export const MAX_MACHINE_UPLOAD_BYTES = 8 * 1024 * 1024 * 1024 // 8 GiB
const MAX_CHUNK_RETRIES = 2

export type UploadProgressPhase = 'uploading' | 'finalizing'

export interface MachineUploadProgress {
  loaded: number
  total: number
  percent: number
  speedBytesPerSec: number
  etaSeconds: number | null
  phase: UploadProgressPhase
}

export interface MachineUploadResult {
  ok: boolean
  path: string
  size: number
}

export interface UploadMachineFileOptions {
  overwrite?: boolean
  onProgress?: (progress: MachineUploadProgress) => void
  signal?: AbortSignal
  chunkThresholdBytes?: number
  authToken?: string
  onUnauthorized?: () => void
}

export function shouldUseChunkedUpload(
  fileSize: number,
  thresholdBytes = CHUNKED_UPLOAD_THRESHOLD_BYTES,
): boolean {
  return Number.isFinite(fileSize) && fileSize > thresholdBytes
}

export function createUploadAbortError(): Error {
  const err = new Error('已取消上传')
  err.name = 'AbortError'
  return err
}

export function isUploadAbortError(err: unknown): boolean {
  return err instanceof Error && err.name === 'AbortError'
}

export function computeUploadProgress(
  loaded: number,
  total: number,
  speedBytesPerSec: number,
  phase: UploadProgressPhase = 'uploading',
): MachineUploadProgress {
  const safeTotal = Math.max(0, total)
  const safeLoaded = safeTotal > 0 ? Math.min(safeTotal, Math.max(0, loaded)) : Math.max(0, loaded)
  const percent =
    phase === 'finalizing'
      ? 100
      : safeTotal > 0
        ? Math.min(99.9, (safeLoaded / safeTotal) * 100)
        : 0
  const safeSpeed = Number.isFinite(speedBytesPerSec) && speedBytesPerSec > 0 ? speedBytesPerSec : 0
  const remaining = Math.max(0, safeTotal - safeLoaded)
  const etaSeconds =
    phase === 'finalizing'
      ? 0
      : safeSpeed > 0 && remaining > 0
        ? Math.ceil(remaining / safeSpeed)
        : null
  return {
    loaded: safeLoaded,
    total: safeTotal,
    percent: Number(percent.toFixed(1)),
    speedBytesPerSec: safeSpeed,
    etaSeconds,
    phase,
  }
}

export function formatUploadSpeed(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec <= 0) return '计算中...'
  if (bytesPerSec >= 1024 * 1024 * 1024) return `${(bytesPerSec / (1024 * 1024 * 1024)).toFixed(2)} GB/s`
  if (bytesPerSec >= 1024 * 1024) return `${(bytesPerSec / (1024 * 1024)).toFixed(1)} MB/s`
  if (bytesPerSec >= 1024) return `${(bytesPerSec / 1024).toFixed(0)} KB/s`
  return `${Math.round(bytesPerSec)} B/s`
}

export function formatUploadEta(etaSeconds: number | null): string {
  if (etaSeconds === null || !Number.isFinite(etaSeconds) || etaSeconds < 0) return ''
  if (etaSeconds < 60) return `剩余 ${Math.max(1, Math.round(etaSeconds))} 秒`
  const mins = Math.floor(etaSeconds / 60)
  const secs = Math.round(etaSeconds % 60)
  if (mins < 60) return secs > 0 ? `剩余 ${mins} 分 ${secs} 秒` : `剩余 ${mins} 分钟`
  const hours = Math.floor(mins / 60)
  const remMins = mins % 60
  return remMins > 0 ? `剩余 ${hours} 小时 ${remMins} 分` : `剩余 ${hours} 小时`
}

export function parseResponseError(status: number, bodyText: string): string {
  const trimmed = (bodyText || '').trim()
  if (trimmed) {
    try {
      const data = JSON.parse(trimmed) as { detail?: unknown; message?: unknown; title?: unknown }
      const msg = data.detail || data.message || data.title
      if (typeof msg === 'string' && msg.trim()) return msg.trim()
    } catch {
      if (trimmed.length <= 300) return trimmed
    }
  }
  if (status === 413) return '上传文件体积超出服务端或代理限制'
  if (status === 401) return '登录已失效，请重新登录'
  if (status === 403) return '无权上传文件到该目录'
  if (status === 502 || status === 504) return '与目标测试机 PZAgent 通信超时或中断，请检查机器在线状态'
  if (status === 0) return '网络连接中断，无法连接到上传服务，请检查网络或测试机状态'
  return `上传失败（HTTP ${status}）`
}

export function parseConflictExpectedOffset(bodyText: string): number | null {
  const msg = parseResponseError(409, bodyText)
  const m = /期望\s*(\d+)/.exec(msg)
  if (!m) return null
  const val = Number(m[1])
  return Number.isFinite(val) && val >= 0 ? val : null
}

interface XhrResponse {
  status: number
  text: string
}

class HttpUploadError extends Error {
  status: number
  bodyText: string
  constructor(status: number, bodyText: string, message?: string) {
    super(message || parseResponseError(status, bodyText))
    this.name = 'HttpUploadError'
    this.status = status
    this.bodyText = bodyText
  }
}

function sendXhr(params: {
  method: string
  url: string
  body?: Document | XMLHttpRequestBodyInit | null
  headers?: Record<string, string>
  signal?: AbortSignal
  onUploadProgress?: (loaded: number, total: number) => void
}): Promise<XhrResponse> {
  return new Promise<XhrResponse>((resolve, reject) => {
    if (params.signal?.aborted) {
      reject(createUploadAbortError())
      return
    }
    const xhr = new XMLHttpRequest()
    xhr.open(params.method, params.url, true)

    if (params.headers) {
      for (const [k, v] of Object.entries(params.headers)) {
        xhr.setRequestHeader(k, v)
      }
    }

    const onAbort = () => {
      xhr.abort()
    }
    params.signal?.addEventListener('abort', onAbort, { once: true })

    const cleanup = () => {
      params.signal?.removeEventListener('abort', onAbort)
    }

    if (params.onUploadProgress) {
      xhr.upload.onprogress = (ev) => {
        params.onUploadProgress?.(ev.loaded, ev.lengthComputable ? ev.total : 0)
      }
    }

    xhr.onload = () => {
      cleanup()
      resolve({ status: xhr.status, text: xhr.responseText || '' })
    }
    xhr.onerror = () => {
      cleanup()
      reject(new HttpUploadError(0, '', '网络连接中断，无法连接到上传服务，请检查网络或测试机状态'))
    }
    xhr.onabort = () => {
      cleanup()
      reject(createUploadAbortError())
    }
    xhr.ontimeout = () => {
      cleanup()
      reject(new HttpUploadError(504, '', '上传超时，请检查测试机连接状态后重试'))
    }

    xhr.send(params.body ?? null)
  })
}

async function sleepWithAbort(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) throw createUploadAbortError()
  await new Promise<void>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      signal?.removeEventListener('abort', onAbort)
      resolve()
    }, ms)
    const onAbort = () => {
      window.clearTimeout(timer)
      reject(createUploadAbortError())
    }
    signal?.addEventListener('abort', onAbort, { once: true })
  })
}

class SpeedTracker {
  private lastTimeMs: number
  private lastLoaded: number
  private emaSpeed = 0

  constructor() {
    this.lastTimeMs = performance.now()
    this.lastLoaded = 0
  }

  sample(loaded: number): number {
    const now = performance.now()
    const dtSec = (now - this.lastTimeMs) / 1000
    const deltaBytes = loaded - this.lastLoaded
    if (dtSec >= 0.2 && deltaBytes >= 0) {
      const inst = deltaBytes / dtSec
      this.emaSpeed = this.emaSpeed > 0 ? this.emaSpeed * 0.65 + inst * 0.35 : inst
      this.lastTimeMs = now
      this.lastLoaded = loaded
    }
    return this.emaSpeed
  }
}

function buildAuthHeaders(token?: string, extra?: Record<string, string>): Record<string, string> {
  const headers: Record<string, string> = { ...(extra || {}) }
  if (token) {
    headers.Authorization = `Bearer ${token}`
  }
  return headers
}

async function uploadSingleRequestXhr(
  code: string,
  dir: string,
  file: File,
  options: UploadMachineFileOptions,
): Promise<MachineUploadResult> {
  const overwrite = options.overwrite ?? true
  const sp = new URLSearchParams()
  if (dir) sp.set('dir', dir)
  sp.set('filename', file.name)
  sp.set('overwrite', overwrite ? 'true' : 'false')

  const fd = new FormData()
  fd.append('dir', dir)
  fd.append('filename', file.name)
  fd.append('file', file)

  const speed = new SpeedTracker()
  const resp = await sendXhr({
    method: 'POST',
    url: `/api/v1/machines/${encodeURIComponent(code)}/files/upload?${sp.toString()}`,
    body: fd,
    headers: buildAuthHeaders(options.authToken),
    signal: options.signal,
    onUploadProgress: (loaded, total) => {
      const effTotal = total > 0 ? total : file.size
      const effLoaded = Math.min(file.size, Math.round((loaded / Math.max(1, effTotal)) * file.size))
      const bps = speed.sample(effLoaded)
      const phase: UploadProgressPhase = effLoaded >= file.size && file.size > 0 ? 'finalizing' : 'uploading'
      options.onProgress?.(computeUploadProgress(effLoaded, file.size, bps, phase))
    },
  })

  if (resp.status === 401) {
    options.onUnauthorized?.()
    throw new HttpUploadError(401, resp.text)
  }
  if (resp.status < 200 || resp.status >= 300) {
    throw new HttpUploadError(resp.status, resp.text)
  }
  options.onProgress?.(computeUploadProgress(file.size, file.size, 0, 'finalizing'))
  return JSON.parse(resp.text) as MachineUploadResult
}

function bestEffortAbortRemoteUpload(code: string, uploadId: string, token?: string) {
  const headers: Record<string, string> = {}
  if (token) headers.Authorization = `Bearer ${token}`
  void fetch(
    `/api/v1/machines/${encodeURIComponent(code)}/files/upload/${encodeURIComponent(uploadId)}`,
    { method: 'DELETE', headers, keepalive: true },
  ).catch(() => {})
}

/**
 * 上传文件至测试机：
 * - 小文件（<= 8 MiB）：单请求流式 XHR 上传并实时上报进度；
 * - 大文件（> 8 MiB）：走 16 MiB 分片流式上传（支持自动重试、实时速率/剩余时间、取消并清理 `.part`），
 *   兼容旧版 PZAgent（若 `/upload/init` 返回 404，<= 250 MiB 自动降级单请求上传，> 250 MiB 给出明确升级提示）。
 */
export async function uploadMachineFileWithProgress(
  code: string,
  dir: string,
  file: File,
  options: UploadMachineFileOptions = {},
): Promise<MachineUploadResult> {
  if (file.size > MAX_MACHINE_UPLOAD_BYTES) {
    throw new Error(`上传文件超过 ${MAX_MACHINE_UPLOAD_BYTES / (1024 * 1024 * 1024)} GB 上限`)
  }
  const overwrite = options.overwrite ?? true
  const threshold = options.chunkThresholdBytes ?? CHUNKED_UPLOAD_THRESHOLD_BYTES

  options.onProgress?.(computeUploadProgress(0, file.size, 0, 'uploading'))

  if (!shouldUseChunkedUpload(file.size, threshold)) {
    return uploadSingleRequestXhr(code, dir, file, options)
  }

  // 1) 初始化分片上传会话
  const initResp = await sendXhr({
    method: 'POST',
    url: `/api/v1/machines/${encodeURIComponent(code)}/files/upload/init`,
    headers: buildAuthHeaders(options.authToken, { 'Content-Type': 'application/json' }),
    body: JSON.stringify({
      dir: dir || undefined,
      filename: file.name,
      total_size: file.size,
      overwrite,
    }),
    signal: options.signal,
  })

  if (initResp.status === 401) {
    options.onUnauthorized?.()
    throw new HttpUploadError(401, initResp.text)
  }

  // 兼容未升级分片接口的旧版 PZAgent（<= 1.5.5）
  if (initResp.status === 404) {
    if (file.size > LEGACY_AGENT_MAX_UPLOAD_BYTES) {
      throw new Error(
        '当前测试机 PZAgent 版本较旧，单文件上传上限为 256 MB；请先在「平台配置 → Agent 版本」将该机器升级至 v1.5.6 及以上版本后再上传大文件。',
      )
    }
    return uploadSingleRequestXhr(code, dir, file, options)
  }

  if (initResp.status < 200 || initResp.status >= 300) {
    throw new HttpUploadError(initResp.status, initResp.text)
  }

  const initData = JSON.parse(initResp.text) as {
    ok: boolean
    upload_id: string
    chunk_size?: number
  }
  const uploadId = initData.upload_id
  const chunkSize = Math.max(
    1024 * 1024,
    Math.min(64 * 1024 * 1024, initData.chunk_size || DEFAULT_CHUNK_SIZE_BYTES),
  )

  const speed = new SpeedTracker()
  let offset = 0

  try {
    // 2) 顺序上传每个 16 MiB 分片（带实时字节级进度与瞬时错误重试）
    while (offset < file.size) {
      if (options.signal?.aborted) {
        throw createUploadAbortError()
      }
      const end = Math.min(file.size, offset + chunkSize)
      const slice = file.slice(offset, end)
      const chunkOffset = offset

      let chunkDone = false
      let lastErr: unknown = null
      for (let attempt = 0; attempt <= MAX_CHUNK_RETRIES; attempt += 1) {
        try {
          const resp = await sendXhr({
            method: 'POST',
            url: `/api/v1/machines/${encodeURIComponent(code)}/files/upload/${encodeURIComponent(uploadId)}/chunk?offset=${chunkOffset}`,
            headers: buildAuthHeaders(options.authToken, {
              'Content-Type': 'application/octet-stream',
            }),
            body: slice,
            signal: options.signal,
            onUploadProgress: (loadedInChunk) => {
              const totalLoaded = Math.min(end, chunkOffset + loadedInChunk)
              const bps = speed.sample(totalLoaded)
              options.onProgress?.(computeUploadProgress(totalLoaded, file.size, bps, 'uploading'))
            },
          })

          if (resp.status === 401) {
            options.onUnauthorized?.()
            throw new HttpUploadError(401, resp.text)
          }
          if (resp.status === 409) {
            // 若前一次分片实际已成功落盘导致重试出现 409，自动对齐到服务端已接收偏移
            const expected = parseConflictExpectedOffset(resp.text)
            if (expected !== null && expected >= end) {
              offset = expected
              chunkDone = true
              break
            }
            throw new HttpUploadError(resp.status, resp.text)
          }
          if (resp.status >= 200 && resp.status < 300) {
            const parsed = JSON.parse(resp.text) as { received_bytes?: number }
            offset = typeof parsed.received_bytes === 'number' ? parsed.received_bytes : end
            const bps = speed.sample(offset)
            options.onProgress?.(computeUploadProgress(offset, file.size, bps, 'uploading'))
            chunkDone = true
            break
          }

          const retryable = resp.status === 502 || resp.status === 503 || resp.status === 504
          lastErr = new HttpUploadError(resp.status, resp.text)
          if (!retryable || attempt >= MAX_CHUNK_RETRIES) {
            throw lastErr
          }
        } catch (err) {
          if (isUploadAbortError(err)) throw err
          const retryable =
            err instanceof HttpUploadError &&
            (err.status === 0 || err.status === 502 || err.status === 503 || err.status === 504)
          lastErr = err
          if (!retryable || attempt >= MAX_CHUNK_RETRIES) {
            throw err
          }
        }
        await sleepWithAbort(500 * (attempt + 1), options.signal)
      }

      if (!chunkDone) {
        throw lastErr instanceof Error ? lastErr : new Error('分片上传失败')
      }
    }

    // 3) 触发远端刷盘与原子落位
    options.onProgress?.(computeUploadProgress(file.size, file.size, 0, 'finalizing'))
    const completeResp = await sendXhr({
      method: 'POST',
      url: `/api/v1/machines/${encodeURIComponent(code)}/files/upload/${encodeURIComponent(uploadId)}/complete`,
      headers: buildAuthHeaders(options.authToken),
      signal: options.signal,
    })
    if (completeResp.status === 401) {
      options.onUnauthorized?.()
      throw new HttpUploadError(401, completeResp.text)
    }
    if (completeResp.status < 200 || completeResp.status >= 300) {
      throw new HttpUploadError(completeResp.status, completeResp.text)
    }
    return JSON.parse(completeResp.text) as MachineUploadResult
  } catch (err) {
    bestEffortAbortRemoteUpload(code, uploadId, options.authToken)
    throw err
  }
}
