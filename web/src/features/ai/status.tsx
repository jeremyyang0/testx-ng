import { useQuery } from '@tanstack/react-query'
import { AlertTriangle } from 'lucide-react'
import { cn } from '@/lib/utils'
import { aiApi } from './api'

export function useAiStatus() {
  const query = useQuery({
    queryKey: ['ai-status'],
    queryFn: aiApi.status,
    staleTime: 60_000,
    retry: false,
  })
  return {
    loading: query.isLoading,
    enabled: query.data?.enabled ?? false,
    reachable: query.data?.reachable ?? false,
    version: query.data?.version ?? null,
    expectedVersion: query.data?.expected_version ?? '',
    versionMismatched: Boolean(query.data?.reachable && !query.data.version_matched),
  }
}

export function AiVersionNotice({ className }: { className?: string }) {
  const { version, expectedVersion, versionMismatched } = useAiStatus()
  if (!versionMismatched) return null
  return (
    <div
      role="alert"
      data-testid="ai-version-notice"
      className={cn(
        'flex items-start gap-2 rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-foreground',
        className,
      )}
    >
      <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warning" />
      <span className="leading-relaxed">
        {`AI 服务版本（${version ?? '未上报'}）与平台版本（${expectedVersion}）不一致，部分功能可能异常，请使用同一版本的镜像重新部署。`}
      </span>
    </div>
  )
}
