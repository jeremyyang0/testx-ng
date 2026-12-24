/**
 * 兼容 HTTPS 安全上下文、内网纯 HTTP（`navigator.clipboard` 不可用）以及 Radix Dialog 焦点陷阱的文本复制工具。
 */
export async function copyTextToClipboard(text: string): Promise<void> {
  if (!text) return
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text)
      return
    } catch {
      // 降级走 execCommand（如异步请求后 user-activation 过期或浏览器权限限制）
    }
  }

  const prevActive = document.activeElement instanceof HTMLElement ? document.activeElement : null
  // 若当前打开了 Radix Dialog，焦点陷阱会阻止 body 下元素获得焦点，必须把临时 textarea 挂载到对话框内部
  const host =
    prevActive?.closest<HTMLElement>('[role="dialog"], [data-slot="dialog-content"]') ??
    document.querySelector<HTMLElement>(
      '[role="dialog"][data-state="open"], [data-slot="dialog-content"][data-state="open"]',
    ) ??
    document.body

  const area = document.createElement('textarea')
  area.value = text
  area.setAttribute('readonly', '')
  area.setAttribute('aria-hidden', 'true')
  area.style.position = 'fixed'
  area.style.top = '0'
  area.style.left = '0'
  area.style.width = '2px'
  area.style.height = '2px'
  area.style.padding = '0'
  area.style.border = '0'
  area.style.outline = 'none'
  area.style.boxShadow = 'none'
  area.style.background = 'transparent'
  area.style.opacity = '0.01'
  area.style.pointerEvents = 'none'
  area.style.fontSize = '16px'

  host.appendChild(area)
  try {
    area.focus({ preventScroll: true })
    area.select()
    area.setSelectionRange(0, text.length)
    const ok = document.execCommand('copy')
    if (!ok) {
      throw new Error('浏览器拒绝写入剪贴板，请手动复制')
    }
  } finally {
    host.removeChild(area)
    if (prevActive && prevActive.isConnected) {
      prevActive.focus({ preventScroll: true })
    }
  }
}
