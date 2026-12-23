import http from 'node:http'
import fs from 'node:fs'
import fsp from 'node:fs/promises'
import path from 'node:path'
import crypto from 'node:crypto'
import { spawn } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { pipeline } from 'node:stream/promises'
import Busboy from 'busboy'
import yauzl from 'yauzl'

const __dirname = path.dirname(fileURLToPath(import.meta.url))

// ---- 配置项 ----
const HOST = process.env.ALLURE_SERVER_HOST || '0.0.0.0'
const PORT = parsePositiveInt(process.env.ALLURE_SERVER_PORT || process.env.PORT, 8000, 1, 65535)
const RESULTS_DIR = path.resolve(process.env.ALLURE_RESULTS_DIR || '/data/results')
const REPORTS_DIR = path.resolve(process.env.ALLURE_REPORTS_DIR || '/data/reports')
const PUBLIC_BASE_URL = (process.env.ALLURE_PUBLIC_BASE_URL || '').trim().replace(/\/+$/, (m, offset) => (offset === 0 ? '/' : ''))
const MAX_CONCURRENCY = parsePositiveInt(process.env.ALLURE_MAX_CONCURRENCY, 2, 1, 16)
const MAX_QUEUE_SIZE = parsePositiveInt(process.env.ALLURE_MAX_QUEUE, 32, 1, 256)
const GENERATE_TIMEOUT_MS = parsePositiveInt(process.env.ALLURE_GENERATE_TIMEOUT_SECS, 600, 10, 7200) * 1000
const MAX_UPLOAD_BYTES = parsePositiveInt(process.env.ALLURE_MAX_UPLOAD_MB, 4096, 1, 16384) * 1024 * 1024
const MAX_EXTRACTED_BYTES = parsePositiveInt(process.env.ALLURE_MAX_EXTRACTED_MB, 8192, 1, 32768) * 1024 * 1024
const NODE_MAX_OLD_SPACE_MB = parsePositiveInt(process.env.ALLURE_NODE_MAX_OLD_SPACE_MB, 4096, 512, 32768)
const REPORT_TTL_DAYS = parseNonNegativeInt(process.env.ALLURE_REPORT_TTL_DAYS, 30)
const STALE_RESULTS_HOURS = parsePositiveInt(process.env.ALLURE_STALE_RESULTS_HOURS, 6, 1, 720)
const KEEP_RESULTS = /^(1|true|yes)$/i.test((process.env.ALLURE_KEEP_RESULTS || '').trim())

const UUID_RE = /^[a-zA-Z0-9_-]{4,128}$/

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.htm': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.gif': 'image/gif',
  '.webp': 'image/webp',
  '.ico': 'image/x-icon',
  '.txt': 'text/plain; charset=utf-8',
  '.log': 'text/plain; charset=utf-8',
  '.csv': 'text/csv; charset=utf-8',
  '.xml': 'application/xml; charset=utf-8',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.ttf': 'font/ttf',
  '.mp4': 'video/mp4',
  '.webm': 'video/webm',
  '.zip': 'application/zip',
  '.pdf': 'application/pdf',
}

function parsePositiveInt(raw, fallback, min, max) {
  const n = Number.parseInt(String(raw ?? ''), 10)
  if (!Number.isFinite(n) || n < min) return fallback
  return Math.min(n, max)
}

function parseNonNegativeInt(raw, fallback) {
  if (raw === undefined || raw === null || String(raw).trim() === '') return fallback
  const n = Number.parseInt(String(raw), 10)
  if (!Number.isFinite(n) || n < 0) return fallback
  return n
}

function resolveAllureCli() {
  const pkgPath = path.resolve(__dirname, 'node_modules', 'allure', 'package.json')
  if (!fs.existsSync(pkgPath)) {
    throw new Error(`Allure package.json not found at ${pkgPath}`)
  }
  const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'))
  const binRel = typeof pkg.bin === 'string' ? pkg.bin : pkg.bin?.allure || './cli.js'
  const cliPath = path.resolve(path.dirname(pkgPath), binRel)
  if (!fs.existsSync(cliPath)) {
    throw new Error(`Allure CLI entry not found at ${cliPath}`)
  }
  return { cliPath, version: String(pkg.version || '3.x') }
}

const { cliPath: ALLURE_CLI_PATH, version: ALLURE_VERSION } = resolveAllureCli()

// ---- 并发限流信号量（避免并发多任务同时触发 Allure 生成导致容器 OOM） ----
class BoundedSemaphore {
  constructor(limit, maxQueue) {
    this.limit = limit
    this.maxQueue = maxQueue
    this.active = 0
    this.waiters = []
  }

  async acquire() {
    if (this.active < this.limit) {
      this.active += 1
      return
    }
    if (this.waiters.length >= this.maxQueue) {
      const err = new Error('报告生成队列已满，请稍后重试')
      err.statusCode = 503
      throw err
    }
    await new Promise((resolve) => this.waiters.push(resolve))
    this.active += 1
  }

  release() {
    this.active = Math.max(0, this.active - 1)
    const next = this.waiters.shift()
    if (next) next()
  }
}

const genSemaphore = new BoundedSemaphore(MAX_CONCURRENCY, MAX_QUEUE_SIZE)

// ---- HTTP 响应辅助 ----
function sendJson(res, statusCode, payload) {
  const body = JSON.stringify(payload)
  res.writeHead(statusCode, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
  })
  res.end(body)
}

async function readJsonBody(req, maxBytes = 64 * 1024) {
  const chunks = []
  let total = 0
  for await (const chunk of req) {
    total += chunk.length
    if (total > maxBytes) {
      const err = new Error('请求体超出大小限制')
      err.statusCode = 413
      throw err
    }
    chunks.push(chunk)
  }
  const text = Buffer.concat(chunks).toString('utf8').trim()
  if (!text) return {}
  try {
    return JSON.parse(text)
  } catch {
    const err = new Error('无效的 JSON 请求体')
    err.statusCode = 400
    throw err
  }
}

// ---- ZIP 安全解压（流式、防 zip-slip 与 zip bomb） ----
function isSubPath(rootDir, targetPath) {
  const rel = path.relative(rootDir, targetPath)
  return Boolean(rel) && !rel.startsWith('..') && !path.isAbsolute(rel)
}

async function extractZipSafely(zipPath, destDir) {
  await fsp.mkdir(destDir, { recursive: true })
  const absRoot = path.resolve(destDir)

  return new Promise((resolve, reject) => {
    yauzl.open(zipPath, { lazyEntries: true }, (openErr, zipfile) => {
      if (openErr || !zipfile) {
        reject(new Error(`无效的 ZIP 压缩包: ${openErr?.message || 'open failed'}`))
        return
      }

      let extractedFiles = 0
      let totalBytes = 0
      let finished = false

      const fail = (err) => {
        if (finished) return
        finished = true
        try {
          zipfile.close()
        } catch {
          // ignore
        }
        reject(err)
      }

      zipfile.on('error', (err) => fail(new Error(`读取 ZIP 失败: ${err.message}`)))
      zipfile.on('end', () => {
        if (!finished) {
          finished = true
          resolve(extractedFiles)
        }
      })

      zipfile.on('entry', (entry) => {
        if (finished) return
        const normalizedName = entry.fileName.replace(/\\/g, '/')
        if (normalizedName.endsWith('/')) {
          zipfile.readEntry()
          return
        }

        const targetPath = path.resolve(absRoot, normalizedName)
        if (!isSubPath(absRoot, targetPath)) {
          // 跳过非法穿越路径
          zipfile.readEntry()
          return
        }

        zipfile.openReadStream(entry, async (streamErr, readStream) => {
          if (streamErr || !readStream) {
            fail(new Error(`解压条目 ${normalizedName} 失败: ${streamErr?.message || 'stream error'}`))
            return
          }
          try {
            await fsp.mkdir(path.dirname(targetPath), { recursive: true })
            const writeStream = fs.createWriteStream(targetPath)
            readStream.on('data', (chunk) => {
              totalBytes += chunk.length
              if (totalBytes > MAX_EXTRACTED_BYTES) {
                readStream.destroy(new Error(`解压总大小超出 ${Math.round(MAX_EXTRACTED_BYTES / 1024 / 1024)}MB 安全上限`))
              }
            })
            await pipeline(readStream, writeStream)
            extractedFiles += 1
            zipfile.readEntry()
          } catch (err) {
            fail(err)
          }
        })
      })

      zipfile.readEntry()
    })
  })
}

// ---- POST /api/result ----
async function handleUploadResult(req, res) {
  const contentType = req.headers['content-type'] || ''
  if (!contentType.toLowerCase().includes('multipart/form-data')) {
    sendJson(res, 400, { error: '请使用 multipart/form-data 上传 Allure 结果压缩包' })
    return
  }

  const resultUuid = crypto.randomUUID()
  const tempZipPath = path.join(RESULTS_DIR, `.upload-${resultUuid}.zip`)
  const targetDir = path.join(RESULTS_DIR, resultUuid)
  await fsp.mkdir(RESULTS_DIR, { recursive: true })

  let receivedFile = false
  let fileTruncated = false

  try {
    await new Promise((resolve, reject) => {
      const busboy = Busboy({
        headers: req.headers,
        limits: {
          fileSize: MAX_UPLOAD_BYTES,
          files: 4,
        },
      })

      let writePromise = null
      let settled = false
      const doneErr = (err) => {
        if (settled) return
        settled = true
        reject(err)
      }

      busboy.on('file', (fieldName, fileStream) => {
        const isAcceptedField =
          fieldName === 'allure_results' || fieldName === 'allureResults' || !receivedFile
        if (!isAcceptedField || receivedFile) {
          fileStream.resume()
          return
        }
        receivedFile = true
        fileStream.on('limit', () => {
          fileTruncated = true
        })
        const outStream = fs.createWriteStream(tempZipPath)
        writePromise = pipeline(fileStream, outStream).catch((err) => {
          doneErr(err)
        })
      })

      busboy.on('error', (err) => doneErr(err))
      busboy.on('finish', async () => {
        try {
          if (writePromise) await writePromise
          if (!settled) {
            settled = true
            resolve()
          }
        } catch (err) {
          doneErr(err)
        }
      })

      req.on('aborted', () => doneErr(new Error('客户端中断了上传连接')))
      req.pipe(busboy)
    })

    if (!receivedFile) {
      sendJson(res, 400, { error: '缺少上传文件字段 allure_results' })
      return
    }
    if (fileTruncated) {
      sendJson(res, 413, {
        error: `上传压缩包超出 ${Math.round(MAX_UPLOAD_BYTES / 1024 / 1024)}MB 限制`,
      })
      return
    }

    const fileCount = await extractZipSafely(tempZipPath, targetDir)
    if (fileCount === 0) {
      await fsp.rm(targetDir, { recursive: true, force: true })
      sendJson(res, 400, { error: '上传的压缩包内不包含有效结果文件' })
      return
    }

    console.log(`[allure-server] uploaded result uuid=${resultUuid} files=${fileCount}`)
    sendJson(res, 200, { uuid: resultUuid, files: fileCount })
  } catch (err) {
    await fsp.rm(targetDir, { recursive: true, force: true }).catch(() => {})
    const code = err?.statusCode || 400
    console.error(`[allure-server] upload failed: ${err?.message || err}`)
    sendJson(res, code, { error: err?.message || '上传或解压 Allure 结果失败' })
  } finally {
    await fsp.rm(tempZipPath, { force: true }).catch(() => {})
  }
}

// ---- 执行 Allure 3 CLI 生成报告 ----
function runAllureGenerate(resultDirs, outputDir) {
  return new Promise((resolve, reject) => {
    const args = [ALLURE_CLI_PATH, 'generate', ...resultDirs, '--output', outputDir]
    const existingNodeOpts = (process.env.NODE_OPTIONS || '').trim()
    const nodeOpts = existingNodeOpts.includes('--max-old-space-size')
      ? existingNodeOpts
      : `${existingNodeOpts} --max-old-space-size=${NODE_MAX_OLD_SPACE_MB}`.trim()
    const child = spawn(process.execPath, args, {
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
      env: {
        ...process.env,
        NO_COLOR: '1',
        NODE_OPTIONS: nodeOpts,
      },
    })

    let outputTail = ''
    const appendTail = (chunk) => {
      outputTail += chunk.toString('utf8')
      if (outputTail.length > 8192) {
        outputTail = outputTail.slice(-8192)
      }
    }
    child.stdout.on('data', appendTail)
    child.stderr.on('data', appendTail)

    let timedOut = false
    const timer = setTimeout(() => {
      timedOut = true
      child.kill('SIGTERM')
      setTimeout(() => child.kill('SIGKILL'), 5000).unref()
    }, GENERATE_TIMEOUT_MS)

    child.on('error', (err) => {
      clearTimeout(timer)
      reject(new Error(`启动 Allure 3 进程失败: ${err.message}`))
    })

    child.on('close', (code) => {
      clearTimeout(timer)
      if (timedOut) {
        reject(new Error(`Allure 报告生成超时（>${Math.round(GENERATE_TIMEOUT_MS / 1000)}s）`))
        return
      }
      if (code !== 0) {
        reject(new Error(`Allure 生成退出码 ${code}: ${outputTail.trim().slice(-500)}`))
        return
      }
      resolve(outputTail)
    })
  })
}

function buildReportUrl(req, reportId) {
  const relPath = `/reports/${encodeURIComponent(reportId)}/index.html`
  if (PUBLIC_BASE_URL === '/') {
    return relPath
  }
  if (PUBLIC_BASE_URL) {
    return `${PUBLIC_BASE_URL}${relPath}`
  }
  const protoHeader = String(req.headers['x-forwarded-proto'] || '').split(',')[0].trim()
  const proto = protoHeader === 'https' ? 'https' : 'http'
  const host = String(req.headers['x-forwarded-host'] || req.headers.host || `127.0.0.1:${PORT}`)
    .split(',')[0]
    .trim()
  return `${proto}://${host}${relPath}`
}

// ---- POST /api/report ----
async function handleGenerateReport(req, res) {
  let body
  try {
    body = await readJsonBody(req)
  } catch (err) {
    sendJson(res, err?.statusCode || 400, { error: err?.message || '无效请求' })
    return
  }

  let uuids = []
  if (typeof body.uuid === 'string' && body.uuid.trim()) {
    uuids = [body.uuid.trim()]
  } else if (Array.isArray(body.results)) {
    uuids = body.results.map((v) => String(v || '').trim()).filter(Boolean)
  }

  if (uuids.length === 0) {
    sendJson(res, 400, { error: '缺少必填字段 uuid' })
    return
  }

  for (const id of uuids) {
    if (!UUID_RE.test(id)) {
      sendJson(res, 400, { error: `非法的 uuid 格式: ${id}` })
      return
    }
  }

  const sourceDirs = uuids.map((id) => path.join(RESULTS_DIR, id))
  for (const dir of sourceDirs) {
    if (!fs.existsSync(dir)) {
      sendJson(res, 404, { error: `未找到对应的结果目录: ${path.basename(dir)}` })
      return
    }
  }

  const reportId = uuids.length === 1 ? uuids[0] : crypto.randomUUID()
  const reportDir = path.join(REPORTS_DIR, reportId)

  try {
    await genSemaphore.acquire()
  } catch (err) {
    sendJson(res, err?.statusCode || 503, { error: err?.message || '服务繁忙' })
    return
  }

  const startedAt = Date.now()
  try {
    await fsp.mkdir(REPORTS_DIR, { recursive: true })
    await fsp.rm(reportDir, { recursive: true, force: true })
    await runAllureGenerate(sourceDirs, reportDir)

    const indexPath = path.join(reportDir, 'index.html')
    if (!fs.existsSync(indexPath)) {
      throw new Error('Allure 执行完成但未产出 index.html')
    }

    const url = buildReportUrl(req, reportId)
    const elapsedMs = Date.now() - startedAt
    console.log(`[allure-server] generated report id=${reportId} elapsed=${elapsedMs}ms url=${url}`)
    sendJson(res, 200, { uuid: reportId, url })
  } catch (err) {
    await fsp.rm(reportDir, { recursive: true, force: true }).catch(() => {})
    console.error(`[allure-server] generate failed id=${reportId}: ${err?.message || err}`)
    sendJson(res, 500, { error: err?.message || 'Allure 报告生成失败' })
  } finally {
    genSemaphore.release()
    if (!KEEP_RESULTS && body.deleteResults !== false) {
      for (const dir of sourceDirs) {
        await fsp.rm(dir, { recursive: true, force: true }).catch(() => {})
      }
    }
  }
}

// ---- GET /reports/<id>/... 静态报告托管 ----
async function handleStaticReport(req, res, pathname) {
  const prefix = '/reports/'
  if (pathname === '/reports') {
    sendJson(res, 404, { error: 'Not Found' })
    return
  }

  let decoded
  try {
    decoded = decodeURIComponent(pathname.slice(prefix.length))
  } catch {
    sendJson(res, 400, { error: 'Invalid path encoding' })
    return
  }

  // `/reports/<id>` 自动补尾部斜杠，保证相对资源路径正确解析
  if (decoded && !decoded.includes('/')) {
    res.writeHead(302, { Location: `/reports/${encodeURIComponent(decoded)}/` })
    res.end()
    return
  }

  const cleanRel = decoded.replace(/^\/+/, '')
  const absReports = path.resolve(REPORTS_DIR)
  let targetPath = path.resolve(absReports, cleanRel)

  if (!isSubPath(absReports, targetPath)) {
    sendJson(res, 403, { error: 'Forbidden' })
    return
  }

  try {
    let stat = await fsp.stat(targetPath)
    if (stat.isDirectory()) {
      targetPath = path.join(targetPath, 'index.html')
      stat = await fsp.stat(targetPath)
    }
    const ext = path.extname(targetPath).toLowerCase()
    const contentType = MIME_TYPES[ext] || 'application/octet-stream'
    res.writeHead(200, {
      'Content-Type': contentType,
      'Content-Length': stat.size,
      'Cache-Control': ext === '.html' ? 'no-cache' : 'public, max-age=86400',
    })
    if (req.method === 'HEAD') {
      res.end()
      return
    }
    fs.createReadStream(targetPath).pipe(res)
  } catch {
    sendJson(res, 404, { error: 'Report file not found' })
  }
}

// ---- 后台定时清理孤儿临时结果与过期报告 ----
async function cleanupDirByAge(dir, maxAgeMs) {
  if (maxAgeMs <= 0 || !fs.existsSync(dir)) return 0
  const cutoff = Date.now() - maxAgeMs
  let removed = 0
  try {
    const entries = await fsp.readdir(dir, { withFileTypes: true })
    for (const entry of entries) {
      const fullPath = path.join(dir, entry.name)
      try {
        const stat = await fsp.stat(fullPath)
        if (stat.mtimeMs < cutoff) {
          await fsp.rm(fullPath, { recursive: true, force: true })
          removed += 1
        }
      } catch {
        // ignore race
      }
    }
  } catch {
    // ignore
  }
  return removed
}

async function runCleanupCycle() {
  const staleRes = await cleanupDirByAge(RESULTS_DIR, STALE_RESULTS_HOURS * 3600 * 1000)
  const expiredRep =
    REPORT_TTL_DAYS > 0 ? await cleanupDirByAge(REPORTS_DIR, REPORT_TTL_DAYS * 24 * 3600 * 1000) : 0
  if (staleRes > 0 || expiredRep > 0) {
    console.log(`[allure-server] cleanup removed stale_results=${staleRes} expired_reports=${expiredRep}`)
  }
}

// ---- 启动 HTTP 服务 ----
await fsp.mkdir(RESULTS_DIR, { recursive: true })
await fsp.mkdir(REPORTS_DIR, { recursive: true })

const server = http.createServer(async (req, res) => {
  try {
    const urlObj = new URL(req.url || '/', `http://${req.headers.host || '127.0.0.1'}`)
    const pathname = urlObj.pathname

    if (req.method === 'GET' && pathname === '/healthz') {
      sendJson(res, 200, {
        status: 'ok',
        engine: 'allure3',
        allure_version: ALLURE_VERSION,
        active_jobs: genSemaphore.active,
        queued_jobs: genSemaphore.waiters.length,
        max_concurrency: MAX_CONCURRENCY,
      })
      return
    }

    if (req.method === 'POST' && pathname === '/api/result') {
      await handleUploadResult(req, res)
      return
    }

    if (req.method === 'POST' && pathname === '/api/report') {
      await handleGenerateReport(req, res)
      return
    }

    if ((req.method === 'GET' || req.method === 'HEAD') && pathname.startsWith('/reports')) {
      await handleStaticReport(req, res, pathname)
      return
    }

    sendJson(res, 404, { error: 'Not Found' })
  } catch (err) {
    console.error(`[allure-server] unhandled error: ${err?.stack || err}`)
    if (!res.headersSent) {
      sendJson(res, 500, { error: 'Internal Server Error' })
    }
  }
})

server.requestTimeout = GENERATE_TIMEOUT_MS + 60_000
server.headersTimeout = 60_000

const cleanupTimer = setInterval(() => {
  void runCleanupCycle()
}, 3600 * 1000)
cleanupTimer.unref()

server.listen(PORT, HOST, () => {
  console.log(
    `[allure-server] listening on http://${HOST}:${PORT} (allure=${ALLURE_VERSION}, concurrency=${MAX_CONCURRENCY}, reports=${REPORTS_DIR}, public_base=${PUBLIC_BASE_URL || '<auto>'})`,
  )
})

const shutdown = (sig) => {
  console.log(`[allure-server] received ${sig}, shutting down...`)
  clearInterval(cleanupTimer)
  server.close(() => process.exit(0))
  setTimeout(() => process.exit(1), 10_000).unref()
}

process.on('SIGTERM', () => shutdown('SIGTERM'))
process.on('SIGINT', () => shutdown('SIGINT'))
