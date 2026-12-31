export type ToolIcon =
  | 'read'
  | 'write'
  | 'edit'
  | 'bash'
  | 'search'
  | 'find'
  | 'list'
  | 'agent'
  | 'capability'
  | 'invoke'
  | 'data'
  | 'chart'
  | 'knowledge'
  | 'attachment'
  | 'skill'
  | 'ask'
  | 'mcp'
  | 'camera'
  | 'tool'

export type ToolSummary = {
  icon: ToolIcon
  verb: string
  target?: string
  full?: string
  code?: boolean
  added?: number
  removed?: number
  note?: string
  warn?: boolean
  machineCode?: string
}

type Args = Record<string, unknown>
const MAX_TARGET = 220

function parseArgs(raw: unknown): Args | null {
  if (!raw) return null
  if (typeof raw === 'object' && !Array.isArray(raw)) return raw as Args
  if (typeof raw !== 'string') return null
  try {
    const value = JSON.parse(raw)
    return value && typeof value === 'object' && !Array.isArray(value) ? (value as Args) : null
  } catch {
    return null
  }
}

const baseName = (path: string) => path.replaceAll('\\', '/').split('/').filter(Boolean).pop() ?? path
const oneLine = (text: string) => text.replace(/\s+/g, ' ').trim().slice(0, MAX_TARGET)

const MACHINE_COMMAND_SUMMARY: Record<string, { icon: ToolIcon; verb: string }> = {
  'machine.file_list': { icon: 'list', verb: '浏览测试机目录' },
  'machine.file_read': { icon: 'read', verb: '读取测试机文件' },
  'machine.file_glob': { icon: 'find', verb: '搜索测试机文件' },
  'machine.file_grep': { icon: 'search', verb: '检索测试机文件内容' },
  'machine.file_write': { icon: 'write', verb: '写入测试机文件' },
  'machine.file_edit': { icon: 'edit', verb: '编辑测试机文件' },
  'machine.screenshot': { icon: 'camera', verb: '采集测试机截屏' },
  'machine.exec': { icon: 'bash', verb: '测试机执行命令' },
  'machine.terminal_open': { icon: 'bash', verb: '打开测试机交互终端' },
  'machine.terminal_exec': { icon: 'bash', verb: '交互终端执行命令' },
  'machine.terminal_send': { icon: 'bash', verb: '交互终端发送输入' },
  'machine.terminal_read': { icon: 'read', verb: '读取交互终端输出' },
  'machine.terminal_list': { icon: 'list', verb: '查看活跃交互终端' },
  'machine.terminal_close': { icon: 'bash', verb: '关闭交互终端' },
  'machine.diagnostic_acquire': { icon: 'bash', verb: '获取并锁定排障测试机' },
  'machine.diagnostic_release': { icon: 'bash', verb: '释放排障测试机' },
  'machine.diagnostic_status': { icon: 'read', verb: '查询排障机状态' },
  'machine.power_on': { icon: 'bash', verb: '唤醒/开启测试机' },
  'machine.power_off': { icon: 'bash', verb: '关闭测试机电源' },
  'machine.reboot': { icon: 'bash', verb: '重启测试机' },
  'machine.get': { icon: 'read', verb: '查看测试机详情' },
}

export function describeWorkspaceTool(name: string, rawArgs?: unknown): ToolSummary {
  const args = parseArgs(rawArgs)
  const str = (k: string) => (typeof args?.[k] === 'string' ? (args[k] as string) : undefined)

  switch (name) {
    case 'capability_search': {
      const q = str('keyword') || str('query') || str('domain')
      return { icon: 'capability', verb: '检索平台能力', ...(q ? { target: oneLine(q), code: true } : {}) }
    }
    case 'capability_describe': {
      const cid = str('command_id')
      return { icon: 'capability', verb: '查看能力参数', ...(cid ? { target: cid, code: true } : {}) }
    }
    case 'capability_invoke': {
      const cid = str('command_id') || ''
      const title = str('title')
      const itemsArr = Array.isArray(args?.items) ? args.items : null
      const stepsArr = Array.isArray(args?.steps) ? args.steps : null
      if (stepsArr && stepsArr.length > 0) {
        return {
          icon: 'invoke',
          verb: '组合执行平台能力',
          ...(title ? { target: oneLine(title) } : {}),
          note: `${stepsArr.length} 步`,
        }
      }
      if (itemsArr && itemsArr.length > 0) {
        return {
          icon: 'invoke',
          verb: '批量调用平台能力',
          ...(cid ? { target: cid, code: true } : title ? { target: oneLine(title) } : {}),
          note: `${itemsArr.length} 项`,
        }
      }
      const payload = parseArgs(args?.payload ?? args?.values)
      const machine = typeof payload?.machine_code === 'string' ? payload.machine_code : undefined
      const path = typeof payload?.path === 'string' ? payload.path : undefined
      const pattern = typeof payload?.pattern === 'string' ? payload.pattern : undefined
      const cmd = typeof payload?.command === 'string' ? payload.command : undefined
      const input = typeof payload?.input === 'string' ? payload.input : undefined
      const signal = typeof payload?.signal === 'string' ? payload.signal : undefined
      const shell = typeof payload?.shell === 'string' ? payload.shell : undefined
      const cwd = typeof payload?.cwd === 'string' ? payload.cwd : undefined
      const sessionId = typeof payload?.session_id === 'string' ? payload.session_id : undefined
      if (cid && MACHINE_COMMAND_SUMMARY[cid]) {
        const meta = MACHINE_COMMAND_SUMMARY[cid]
        const termTarget =
          cmd
            ? oneLine(cmd)
            : input
              ? oneLine(input)
              : signal
                ? signal
                : shell
                  ? cwd
                    ? `${shell} · ${baseName(cwd)}`
                    : shell
                  : sessionId
                    ? sessionId.slice(0, 8)
                    : undefined
        const target = pattern ? oneLine(pattern) : path ? baseName(path) : termTarget ?? machine
        const full = pattern || path || cmd || input || signal || cwd || sessionId || machine
        return {
          icon: meta.icon,
          verb: meta.verb,
          ...(target ? { target, full, code: Boolean(cmd || pattern || input || signal) } : {}),
          ...(machine && target !== machine ? { note: machine } : {}),
          ...(machine ? { machineCode: machine } : {}),
        }
      }
      return {
        icon: 'invoke',
        verb: cid ? '调用平台能力' : '执行平台操作',
        ...(cid ? { target: cid, code: true } : {}),
        ...(machine ? { machineCode: machine } : {}),
      }
    }
    case 'analytics_meta':
      return { icon: 'data', verb: '查询指标目录' }
    case 'create_downloadable_file': {
      const fn = str('filename')
      return { icon: 'write', verb: '生成可下载文件', ...(fn ? { target: baseName(fn), full: fn, code: true } : {}) }
    }
    case 'analytics_query': {
      const title = str('title')
      const ds = str('dataset')
      return {
        icon: 'chart',
        verb: title ? `查询 ${title}` : '执行语义分析',
        ...(!title && ds ? { target: ds, code: true } : {}),
      }
    }
    case 'load_skill': {
      const slug = str('slug') || str('name')
      const file = str('file') || str('path')
      return {
        icon: 'skill',
        verb: '加载技能',
        ...(slug ? { target: slug, full: file ? `${slug}/${file}` : slug } : {}),
        ...(file && file !== 'SKILL.md' ? { note: baseName(file) } : {}),
      }
    }
    case 'ask_user':
    case 'askUser': {
      const q = str('question')
      return { icon: 'ask', verb: '询问用户', ...(q ? { target: oneLine(q), full: q } : {}) }
    }
    case 'list_attachments': {
      const pat = str('pattern')
      return { icon: 'attachment', verb: '列举会话附件', ...(pat ? { target: oneLine(pat), code: true } : {}) }
    }
    case 'grep_attachment': {
      const pat = str('pattern')
      return { icon: 'search', verb: '检索附件内容', ...(pat ? { target: oneLine(pat), full: pat, code: true } : {}) }
    }
    case 'query_attachment_json': {
      const p = str('path') || str('group_by')
      return { icon: 'data', verb: '查询附件 JSON', ...(p ? { target: oneLine(p), code: true } : {}) }
    }
    case 'read_attachment': {
      const id = str('attachment_id')
      return { icon: 'attachment', verb: '读取会话附件', ...(id ? { target: id.slice(0, 8), code: true } : {}) }
    }
    case 'knowledge_catalog': {
      const kb = str('kb_id') || str('space_id')
      return { icon: 'knowledge', verb: '浏览知识库目录', ...(kb ? { target: kb.slice(0, 8), code: true } : {}) }
    }
    case 'knowledge_search': {
      const q = str('query')
      const mode = str('mode')
      return {
        icon: 'knowledge',
        verb: '检索知识库',
        ...(q ? { target: oneLine(q), full: q } : {}),
        ...(mode && mode !== 'hybrid' ? { note: mode } : {}),
      }
    }
    case 'knowledge_read_document': {
      const doc = str('doc_id')
      return {
        icon: 'knowledge',
        verb: '精读知识文档',
        ...(doc ? { target: doc.slice(0, 8), code: true } : {}),
      }
    }
    case 'knowledge_read_image': {
      const idx = args?.asset_index
      return {
        icon: 'camera',
        verb: '查看文档插图',
        ...(idx !== undefined ? { target: `#${idx}` } : {}),
      }
    }
    case 'code_enter': {
      const kb = str('kb_id')
      return {
        icon: 'knowledge',
        verb: '进入代码知识库',
        ...(kb ? { target: kb.slice(0, 8), code: true } : {}),
      }
    }
    case 'code_read_guide': {
      const slug = str('slug')
      return {
        icon: 'read',
        verb: '阅读代码模块导览',
        ...(slug ? { target: slug, code: true } : {}),
      }
    }
    case 'code_search': {
      const q = str('query')
      const mode = str('mode')
      return {
        icon: 'search',
        verb: mode === 'grep' || mode === 'regex' ? '精准扫描源码' : '检索代码库',
        ...(q ? { target: oneLine(q), full: q, code: true } : {}),
        ...(mode ? { note: mode } : {}),
      }
    }
    case 'code_symbol': {
      const q = str('query')
      const mode = str('mode')
      const verbMap: Record<string, string> = {
        hierarchy: '追踪类继承树',
        callers: '追踪调用与信号槽',
        api_links: '串联前后端接口',
        definition: '定位代码符号',
      }
      return {
        icon: 'find',
        verb: (mode && verbMap[mode]) || '查询代码符号',
        ...(q ? { target: oneLine(q), full: q, code: true } : {}),
      }
    }
    case 'code_ui': {
      const q = str('query') || str('owner')
      const mode = str('mode')
      const verbMap: Record<string, string> = {
        i18n: '反查界面翻译',
        entries: '定位功能入口',
        widgets: '查询界面控件与边界',
      }
      return {
        icon: 'find',
        verb: (mode && verbMap[mode]) || '查询界面结构',
        ...(q ? { target: oneLine(q), full: q } : {}),
      }
    }
    case 'code_read': {
      const p = str('path')
      const ls = typeof args?.start_line === 'number' ? args.start_line : undefined
      const le = typeof args?.end_line === 'number' ? args.end_line : undefined
      const lineNote = ls ? (le && le > ls ? `L${ls}-L${le}` : `L${ls}`) : undefined
      return {
        icon: 'read',
        verb: '精读源码片段',
        ...(p ? { target: baseName(p), full: p, code: true } : {}),
        ...(lineNote ? { note: lineNote } : {}),
      }
    }
    case 'code_diff': {
      const baseRef = str('base_ref')
      const headRef = str('head_ref')
      const target = baseRef ? (headRef ? `${baseRef}..${headRef}` : baseRef) : undefined
      return {
        icon: 'data',
        verb: '对比代码版本变更',
        ...(target ? { target: oneLine(target), code: true } : {}),
      }
    }
    case 'subagent': {
      const role = str('role')
      const task = str('task')
      const mode = str('mode')
      const target = role ? oneLine(role) : task ? oneLine(task) : undefined
      return {
        icon: 'agent',
        verb: '派遣子 Agent',
        ...(target ? { target, full: task || role } : {}),
        ...(mode === 'full' ? { note: '全权限' } : mode === 'readonly' ? { note: '只读' } : {}),
      }
    }
    case 'send_message': {
      const recipient = str('recipient')
      const title = str('title')
      const message = str('message')
      const toParent = !recipient || recipient.toLowerCase() === 'parent'
      if (toParent) {
        const target = title ? oneLine(title) : message ? oneLine(message) : undefined
        return {
          icon: 'agent',
          verb: '汇报主 Agent',
          ...(target ? { target, full: title || message } : {}),
        }
      }
      return {
        icon: 'agent',
        verb: '向子 Agent 发送指令',
        target: recipient,
        full: message ? `${recipient}: ${message}` : recipient,
        code: true,
      }
    }
    default: {
      if (name.startsWith('mcp__') || name.includes('__')) {
        return { icon: 'mcp', verb: '调用 MCP 工具', target: name, code: true }
      }
      return { icon: 'tool', verb: name || '工具' }
    }
  }
}

export function toolTitle(summary: ToolSummary, state: 'running' | 'done' | 'failed') {
  const parts = [summary.verb, summary.target, summary.note].filter(Boolean).join(' ')
  return state === 'running' ? `${parts}…` : state === 'failed' ? `${parts} 失败` : parts
}
