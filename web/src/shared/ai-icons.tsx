import type { SVGProps } from 'react'
import { cn } from '@/lib/utils'

/**
 * TestX 智测专属标志：极简圆润面罩 + 双光眸 + 顶置探针天线，
 * 与伴随宠物「小测」视觉语言一致，替代通用的星形/火花图标。
 */
export function AiMarkIcon({ className, ...props }: SVGProps<SVGSVGElement>) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.85}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={cn('size-4 shrink-0', className)}
      {...props}
    >
      <path d="M12 6.8V4.2" />
      <circle cx="12" cy="2.9" r="1.25" fill="currentColor" stroke="none" />
      <rect x="3" y="6.8" width="18" height="13.2" rx="6.6" />
      <circle cx="9.2" cy="13.4" r="1.45" fill="currentColor" stroke="none" />
      <circle cx="14.8" cy="13.4" r="1.45" fill="currentColor" stroke="none" />
    </svg>
  )
}
