import type { HLJSApi } from 'highlight.js'

let hljsPromise: Promise<HLJSApi> | null = null

/**
 * 纯离线按需加载 highlight.js/lib/core 与常用测试/研发语言（独立异步分包，不增大首屏体积、零外部 CDN）。
 */
async function loadHighlighter(): Promise<HLJSApi> {
  if (!hljsPromise) {
    hljsPromise = (async () => {
      const [
        { default: hljs },
        rust,
        python,
        typescript,
        javascript,
        json,
        yaml,
        xml,
        css,
        bash,
        powershell,
        dos,
        sql,
        go,
        java,
        c,
        cpp,
        csharp,
        cmake,
        diff,
        markdown,
        ini,
        dockerfile,
        plaintext,
      ] = await Promise.all([
        import('highlight.js/lib/core'),
        import('highlight.js/lib/languages/rust'),
        import('highlight.js/lib/languages/python'),
        import('highlight.js/lib/languages/typescript'),
        import('highlight.js/lib/languages/javascript'),
        import('highlight.js/lib/languages/json'),
        import('highlight.js/lib/languages/yaml'),
        import('highlight.js/lib/languages/xml'),
        import('highlight.js/lib/languages/css'),
        import('highlight.js/lib/languages/bash'),
        import('highlight.js/lib/languages/powershell'),
        import('highlight.js/lib/languages/dos'),
        import('highlight.js/lib/languages/sql'),
        import('highlight.js/lib/languages/go'),
        import('highlight.js/lib/languages/java'),
        import('highlight.js/lib/languages/c'),
        import('highlight.js/lib/languages/cpp'),
        import('highlight.js/lib/languages/csharp'),
        import('highlight.js/lib/languages/cmake'),
        import('highlight.js/lib/languages/diff'),
        import('highlight.js/lib/languages/markdown'),
        import('highlight.js/lib/languages/ini'),
        import('highlight.js/lib/languages/dockerfile'),
        import('highlight.js/lib/languages/plaintext'),
      ])
      hljs.registerLanguage('rust', rust.default)
      hljs.registerLanguage('python', python.default)
      hljs.registerLanguage('typescript', typescript.default)
      hljs.registerLanguage('javascript', javascript.default)
      hljs.registerLanguage('json', json.default)
      hljs.registerLanguage('yaml', yaml.default)
      hljs.registerLanguage('xml', xml.default)
      hljs.registerLanguage('css', css.default)
      hljs.registerLanguage('bash', bash.default)
      hljs.registerLanguage('powershell', powershell.default)
      hljs.registerLanguage('dos', dos.default)
      hljs.registerLanguage('sql', sql.default)
      hljs.registerLanguage('go', go.default)
      hljs.registerLanguage('java', java.default)
      hljs.registerLanguage('c', c.default)
      hljs.registerLanguage('cpp', cpp.default)
      hljs.registerLanguage('csharp', csharp.default)
      hljs.registerLanguage('cmake', cmake.default)
      hljs.registerLanguage('diff', diff.default)
      hljs.registerLanguage('markdown', markdown.default)
      hljs.registerLanguage('ini', ini.default)
      hljs.registerLanguage('dockerfile', dockerfile.default)
      hljs.registerLanguage('plaintext', plaintext.default)
      return hljs
    })()
  }
  return hljsPromise
}

/**
 * 将 highlight.js 输出的整块高亮 HTML 按换行符安全拆分为逐行独立合法的 HTML，
 * 跨行标签（如多行注释、多行字符串）自动在行尾闭合并在下一行重新打开。
 */
export function splitHighlightedHtmlByLine(highlightedHtml: string): string[] {
  const openStack: string[] = []
  const lines: string[] = []
  let current = ''

  const tokenRe = /(<span\b[^>]*>|<\/span>|\r?\n)/g
  let lastIdx = 0
  let match: RegExpExecArray | null

  while ((match = tokenRe.exec(highlightedHtml)) !== null) {
    if (match.index > lastIdx) {
      current += highlightedHtml.slice(lastIdx, match.index)
    }
    const token = match[0]
    if (token === '\n' || token === '\r\n') {
      for (let i = openStack.length - 1; i >= 0; i -= 1) {
        current += '</span>'
      }
      lines.push(current)
      current = openStack.join('')
    } else if (token === '</span>') {
      if (openStack.length > 0) openStack.pop()
      current += token
    } else {
      openStack.push(token)
      current += token
    }
    lastIdx = match.index + token.length
  }

  if (lastIdx < highlightedHtml.length) {
    current += highlightedHtml.slice(lastIdx)
  }
  for (let i = openStack.length - 1; i >= 0; i -= 1) {
    current += '</span>'
  }
  lines.push(current)
  return lines
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
}

/** 高亮代码并返回逐行安全 HTML 数组（超出 250 KiB 自动退回纯文本转义以保证瞬时流畅渲染）。 */
export async function highlightCodeLines(
  code: string,
  language: string | null,
): Promise<string[]> {
  const normalized = code.replace(/\r\n/g, '\n')
  if (!language || normalized.length > 260_000) {
    return normalized.split('\n').map(escapeHtml)
  }
  try {
    const hljs = await loadHighlighter()
    const effectiveLang = hljs.getLanguage(language) ? language : 'plaintext'
    const res = hljs.highlight(normalized, { language: effectiveLang, ignoreIllegals: true })
    return splitHighlightedHtmlByLine(res.value)
  } catch {
    return normalized.split('\n').map(escapeHtml)
  }
}
