export const COMPOSER_MIN_HEIGHT_PX = 52
export const COMPOSER_MAX_HEIGHT_DOCK_PX = 208
export const COMPOSER_MAX_HEIGHT_FULL_PX = 240

export interface ComposerTextareaLayout {
  height: number
  overflowY: 'hidden' | 'auto'
}

/**
 * 计算自适应高度输入框的像素高度与滚动条开关：
 * - 随内容行数增高；
 * - 低于 minHeight 时保持舒适最小高度；
 * - 超出 maxHeight 后锁死高度并切换为内部纵向滚动。
 */
export function computeComposerTextareaLayout(
  scrollHeight: number,
  minHeight = COMPOSER_MIN_HEIGHT_PX,
  maxHeight = COMPOSER_MAX_HEIGHT_FULL_PX,
): ComposerTextareaLayout {
  const safeMin = Math.max(0, Math.round(minHeight))
  const safeMax = Math.max(safeMin, Math.round(maxHeight))
  const safeScroll = Number.isFinite(scrollHeight) ? scrollHeight : safeMin
  const clamped = Math.min(safeMax, Math.max(safeMin, Math.ceil(safeScroll)))
  return {
    height: clamped,
    overflowY: safeScroll > safeMax ? 'auto' : 'hidden',
  }
}
