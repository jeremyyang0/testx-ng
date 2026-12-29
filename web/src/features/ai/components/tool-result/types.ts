import type { FileViewerTarget } from '../../file-viewer-utils'

export type ToolVisualContext = {
  toolName?: string
  commandId?: string
  commandInput?: string
  machineCode?: string
  isError: boolean
  pending: boolean
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
}

export type ParsedToolArgs = {
  rawText: string
  parsed: Record<string, unknown> | null
  commandId?: string
  /** 去除冗余外层包裹（如 capability_invoke 的 values/payload）后的展示用参数对象 */
  displayParams: Record<string, unknown> | null
  batchItems?: unknown[]
  planSteps?: Array<{ command_id?: string; values?: Record<string, unknown> }>
}

export type ParsedToolOutput = {
  rawText: string
  /** 解析后的 JSON 值（或从 details 兜底恢复的结构化对象） */
  json: unknown | null
  /** 是否存在有效 JSON 可用于「JSON」模式切换 */
  hasJson: boolean
  /** 原始文本是否为被截断的不完整 JSON */
  truncatedJson: boolean
  /** 若原始输出带 "用户已回复: {...}" 等前缀 */
  prefixText?: string
  /** 顶层信封拆包结果（{ ok, message, error, data }） */
  envelope: {
    ok?: boolean
    message?: string
    error?: string
    data?: unknown
    overflowAttachmentId?: string
    overflowHint?: string
    truncated?: boolean
  } | null
}

/** 常见平台字段键 -> 简洁中文标签 */
export const FIELD_LABEL_MAP: Record<string, string> = {
  id: 'ID',
  uuid: 'ID',
  name: '名称',
  title: '标题',
  label: '名称',
  code: '编码',
  slug: '标识',
  key: '键',
  description: '描述',
  summary: '摘要',
  message: '说明',
  msg: '说明',
  detail: '详情',
  details: '详情',
  error: '错误',
  error_message: '错误信息',
  reason: '原因',
  status: '状态',
  status_label: '状态',
  state: '状态',
  phase: '阶段',
  mode: '模式',
  mode_used: '检索模式',
  type: '类型',
  kind: '类型',
  category: '分类',
  domain: '业务域',
  command_id: '能力 ID',
  command: '命令',
  action: '操作',
  method: '方法',
  ok: '结果',
  success: '是否成功',
  enabled: '启用',
  disabled: '禁用',
  active: '启用',
  is_default: '默认',
  required: '必填',
  readonly: '只读',
  danger: '高危',
  batchable: '支持批量',
  project_id: '项目 ID',
  project_name: '项目名称',
  project: '项目',
  template_id: '模板 ID',
  template_name: '模板名称',
  task_id: '任务 ID',
  task_name: '任务名称',
  execution_id: '执行 ID',
  run_id: '运行 ID',
  audit_id: '审计 ID',
  session_id: '会话 ID',
  doc_id: '文档 ID',
  kb_id: '知识库 ID',
  kb_name: '知识库',
  space_id: '空间 ID',
  space_name: '知识空间',
  attachment_id: '附件 ID',
  subagent_id: '子 Agent ID',
  machine_id: '机器 ID',
  machine_code: '测试机',
  machine_name: '测试机名称',
  hostname: '主机名',
  host: '主机',
  ip: 'IP 地址',
  ip_address: 'IP 地址',
  port: '端口',
  os: '系统',
  platform: '平台',
  arch: '架构',
  online: '在线',
  has_screen: '桌面画面',
  agent_version: 'Agent 版本',
  framework: '测试框架',
  framework_id: '框架 ID',
  framework_name: '测试框架',
  test_framework: '测试框架',
  project_type: '项目类型',
  project_types: '项目类型',
  project_path: '项目路径',
  project_ids: '关联项目',
  machine_ids: '测试机列表',
  machine_codes: '测试机',
  advertise_host: '访问地址',
  advertise_port: '访问端口',
  listen_port: '监听端口',
  agent_status: 'Agent 状态',
  agent_instance_id: '实例 ID',
  agent_sync_version: '同步版本',
  os_type: '操作系统',
  os_name: '操作系统',
  os_version: '系统版本',
  cpu_cores: 'CPU 核数',
  memory_mb: '内存 (MB)',
  memory_gb: '内存 (GB)',
  automation_coverage: '自动化覆盖率',
  require_failure_handling: '失败需处理',
  support_distributed: '支持分布式',
  execution_spec_override: '执行规格覆写',
  deleted: '已删除',
  doc_ids: '文档 ID',
  kb_ids: '知识库 ID',
  space_ids: '空间 ID',
  credential_id: '凭证 ID',
  max_parallel: '最大并行',
  max_clones: '最大克隆数',
  cron_expr: '定时表达式',
  schedule: '定时计划',
  run_status: '运行状态',
  task_status: '任务状态',
  clone_status: '克隆状态',
  sync_status: '同步状态',
  repo_url: '代码仓库',
  git_repo: '代码仓库',
  git_url: '代码仓库',
  branch: '分支',
  git_branch: '分支',
  commit: '提交',
  git_commit: '提交',
  work_dir: '工作目录',
  workdir: '工作目录',
  cwd: '工作目录',
  path: '路径',
  relative_path: '相对路径',
  file_path: '文件路径',
  filename: '文件名',
  file_name: '文件名',
  file_ext: '格式',
  extension: '扩展名',
  mime_type: '文件类型',
  encoding: '编码',
  pattern: '匹配模式',
  glob: '文件过滤',
  query: '检索词',
  keyword: '关键词',
  filter: '过滤条件',
  filters: '过滤条件',
  dataset: '数据集',
  measures: '度量指标',
  dimensions: '维度',
  time_range: '时间范围',
  sort: '排序',
  sort_by: '排序字段',
  sort_order: '排序方向',
  order: '排序',
  group_by: '分组字段',
  fields: '字段',
  shell: 'Shell',
  exit_code: '退出码',
  stdout: '标准输出',
  stderr: '错误输出',
  output: '输出',
  content: '内容',
  old_text: '替换前文本',
  new_text: '替换后文本',
  input: '输入',
  signal: '信号',
  timeout: '超时',
  timeout_secs: '超时(秒)',
  wait_ms: '等待(ms)',
  cursor: '游标',
  next_cursor: '下一游标',
  offset: '偏移',
  offset_line: '起始行',
  start_line: '起始行',
  end_line: '结束行',
  limit: '条数上限',
  limit_lines: '读取行数',
  tail_lines: '末尾行数',
  max_lines: '最大行数',
  max_bytes: '字节上限',
  max_matches: '最大命中',
  context_lines: '上下文行',
  is_regex: '正则匹配',
  case_insensitive: '忽略大小写',
  top_k: '返回条数',
  around_chunk: '定位分块',
  start_chunk: '起始分块',
  chunk_index: '分块序号',
  chunk_count: '分块数',
  image_count: '图片数',
  page_no: '页码',
  heading_path: '章节路径',
  score: '相关度',
  size: '大小',
  size_bytes: '文件大小',
  bytes: '大小',
  compressed_bytes: '压缩大小',
  width: '宽度',
  height: '高度',
  backend: '引擎',
  line_count: '行数',
  total_lines: '总行数',
  total: '总数',
  count: '数量',
  returned: '返回数',
  row_count: '行数',
  succeeded_count: '成功数',
  failed_count: '失败数',
  passed: '通过',
  failed: '失败',
  skipped: '跳过',
  broken: '异常',
  pass_rate: '通过率',
  coverage: '覆盖率',
  auto_coverage: '自动化覆盖率',
  parallelism: '并行数',
  distributed: '分布式',
  truncated: '已截断',
  parse_status: '解析状态',
  priority: '优先级',
  severity: '严重级别',
  tags: '标签',
  labels: '标签',
  role: '角色',
  owner: '负责人',
  username: '用户',
  created_by: '创建人',
  created_at: '创建时间',
  updated_at: '更新时间',
  started_at: '开始时间',
  finished_at: '结束时间',
  ended_at: '结束时间',
  expires_at: '过期时间',
  last_heartbeat_at: '最后心跳',
  mtime: '修改时间',
  modified_at: '修改时间',
  duration_ms: '耗时',
  duration: '耗时',
  url: '链接',
  download_url: '下载地址',
  preview: '预览',
  note: '提示',
  question: '问题',
  selected: '已选',
  custom_text: '补充说明',
  recipient: '接收者',
  ref: '引用编号',
  version: '版本',
}

/** 表格自动选列优先级（越高越靠前展示） */
export const COLUMN_PRIORITY: Record<string, number> = {
  name: 100,
  title: 99,
  label: 98,
  file_name: 97,
  filename: 97,
  machine_code: 96,
  code: 94,
  command_id: 93,
  id: 62,
  status: 92,
  state: 91,
  agent_status: 90,
  task_status: 90,
  run_status: 90,
  parse_status: 88,
  online: 87,
  mode: 86,
  type: 84,
  kind: 83,
  domain: 82,
  framework_name: 82,
  framework: 80,
  test_framework: 80,
  project_name: 79,
  project_types: 77,
  branch: 76,
  ip: 75,
  advertise_host: 74,
  os: 74,
  os_type: 74,
  agent_version: 72,
  has_screen: 71,
  pass_rate: 73,
  passed: 72,
  failed: 71,
  total: 70,
  count: 70,
  automation_coverage: 69,
  chunk_count: 68,
  size_bytes: 66,
  size: 66,
  relative_path: 65,
  path: 65,
  support_distributed: 62,
  require_failure_handling: 61,
  summary: 60,
  description: 58,
  message: 56,
  error: 55,
  created_at: 48,
  updated_at: 46,
  mtime: 45,
  agent_instance_id: 12,
  agent_sync_version: 10,
  execution_spec_override: 5,
}

export type SemanticTone = 'success' | 'danger' | 'warning' | 'info' | 'neutral'

const STATUS_META: Record<string, { label: string; tone: SemanticTone }> = {
  ok: { label: '正常', tone: 'success' },
  success: { label: '成功', tone: 'success' },
  succeeded: { label: '成功', tone: 'success' },
  passed: { label: '通过', tone: 'success' },
  done: { label: '已完成', tone: 'success' },
  completed: { label: '已完成', tone: 'success' },
  confirmed: { label: '已提交', tone: 'success' },
  online: { label: '在线', tone: 'success' },
  idle: { label: '空闲', tone: 'success' },
  ready: { label: '就绪', tone: 'success' },
  indexed: { label: '已索引', tone: 'success' },
  active: { label: '活跃', tone: 'success' },
  healthy: { label: '健康', tone: 'success' },

  running: { label: '运行中', tone: 'info' },
  executing: { label: '执行中', tone: 'info' },
  busy: { label: '忙碌', tone: 'info' },
  queued: { label: '排队中', tone: 'info' },
  pending: { label: '等待中', tone: 'warning' },
  processing: { label: '处理中', tone: 'info' },
  cloning: { label: '克隆中', tone: 'info' },
  read: { label: '只读', tone: 'info' },

  write: { label: '写操作', tone: 'warning' },
  partial: { label: '部分成功', tone: 'warning' },
  warning: { label: '警告', tone: 'warning' },
  skipped: { label: '跳过', tone: 'neutral' },
  cancelled: { label: '已取消', tone: 'neutral' },
  canceled: { label: '已取消', tone: 'neutral' },
  aborted: { label: '已中止', tone: 'warning' },
  expired: { label: '已过期', tone: 'neutral' },
  offline: { label: '离线', tone: 'neutral' },
  stopped: { label: '已停止', tone: 'neutral' },
  closed: { label: '已关闭', tone: 'neutral' },
  disabled: { label: '已禁用', tone: 'neutral' },

  failed: { label: '失败', tone: 'danger' },
  error: { label: '错误', tone: 'danger' },
  broken: { label: '异常', tone: 'danger' },
  timeout: { label: '超时', tone: 'danger' },
  unhealthy: { label: '异常', tone: 'danger' },
  rejected: { label: '已拒绝', tone: 'danger' },
}

export function fieldLabel(key: string): string {
  if (FIELD_LABEL_MAP[key]) return FIELD_LABEL_MAP[key]
  const lower = key.toLowerCase()
  if (FIELD_LABEL_MAP[lower]) return FIELD_LABEL_MAP[lower]
  return key.replace(/_/g, ' ')
}

export function resolveStatusMeta(value: unknown): { label: string; tone: SemanticTone } | null {
  if (typeof value !== 'string') return null
  const key = value.trim().toLowerCase()
  return STATUS_META[key] ?? null
}

export function tonePillClass(tone: SemanticTone): string {
  switch (tone) {
    case 'success':
      return 'border-emerald-500/25 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
    case 'danger':
      return 'border-destructive/25 bg-destructive/10 text-destructive'
    case 'warning':
      return 'border-amber-500/25 bg-amber-500/10 text-amber-700 dark:text-amber-300'
    case 'info':
      return 'border-blue-500/25 bg-blue-500/10 text-blue-700 dark:text-blue-300'
    default:
      return 'border-border/80 bg-muted/70 text-muted-foreground'
  }
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B'
  if (bytes < 1024) return `${Math.round(bytes)} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`
}

const ISO_DATE_RE = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?$/
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

export function isIsoDateString(v: string): boolean {
  return v.length >= 19 && v.length <= 40 && ISO_DATE_RE.test(v)
}

export function isUuidString(v: string): boolean {
  return v.length === 36 && UUID_RE.test(v)
}

export function formatShortDateTime(iso: string): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  const now = new Date()
  const sameYear = d.getFullYear() === now.getFullYear()
  const pad = (n: number) => String(n).padStart(2, '0')
  const datePart = sameYear
    ? `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
    : `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
  return `${datePart} ${pad(d.getHours())}:${pad(d.getMinutes())}`
}

export function formatMsDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return '0ms'
  if (ms < 1000) return `${Math.round(ms)}ms`
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`
  const sec = Math.floor(ms / 1000)
  return `${Math.floor(sec / 60)}m ${sec % 60}s`
}

export function shortUuid(id: string): string {
  return id.length > 13 ? `${id.slice(0, 8)}…` : id
}

export function isPlainObject(v: unknown): v is Record<string, unknown> {
  return Boolean(v) && typeof v === 'object' && !Array.isArray(v)
}

/** 屏蔽内部框架/元数据噪声键（仍在原始 JSON 视图中完整保留） */
export const HIDDEN_META_KEYS = new Set([
  'rpi.providerContext',
  '_truncated',
  'overflow_attachment_id',
  'overflow_hint',
  'cleaned',
])

export function isEmptyDisplayValue(v: unknown, depth = 0): boolean {
  if (v === null || v === undefined) return true
  if (typeof v === 'string' && v.trim() === '') return true
  if (Array.isArray(v)) {
    return v.length === 0 || (depth < 4 && v.every((item) => isEmptyDisplayValue(item, depth + 1)))
  }
  if (isPlainObject(v)) {
    const entries = Object.entries(v).filter(([k]) => !HIDDEN_META_KEYS.has(k))
    if (entries.length === 0) return true
    if (depth < 4) {
      return entries.every(([, val]) => isEmptyDisplayValue(val, depth + 1))
    }
    return false
  }
  return false
}

export function isGenericOkMessage(msg?: string): boolean {
  if (!msg) return true
  const s = msg.trim().toLowerCase()
  return s === '' || s === 'ok' || s === 'success' || s === 'succeeded' || s === 'done'
}
