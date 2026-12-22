import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'

export const statusLabels: Record<string, string> = {
  created: '已创建',
  queued: '已入队',
  waiting_resources: '等待资源',
  pending: '待执行',
  dispatched: '已下发',
  preparing: '准备中',
  collecting: '收集用例',
  running: '运行中',
  aggregating: '聚合报告',
  completed: '已完成',
  passed: '通过',
  failed: '失败',
  cancelled: '已取消',
  cancelling: '取消中',
  timeout: '超时',
  error: '错误',
  skipped: '跳过',
  online: '在线',
  offline: '离线',
  idle: '空闲',
  busy: '忙碌',
  maintenance: '维护中',
  deleting: '删除中',
  powered_off_managed: '已关机待唤醒',
  starting: '开机中',
  stopping: '关机中',
  stopped: '已关机',
  suspended: '已挂起',
  graceful_stopping: '优雅关机中',
  waiting_ready: '等待就绪',
  preparing_template: '模板机预执行',
  cloning: '克隆中',
  configuring: '配置中',
  booting: '启动中',
  waiting_claim: '等待认领',
  succeeded: '成功',
  allocated: '已分配',
  releasing: '释放中',
  released: '已释放',
  distributed: '分布式',
  standalone: '独立节点',
  master: '主节点',
  collector: '收集节点',
  worker: '子节点',
  client: '子节点',
  aggregator: '聚合节点',
  pending_handle: '待处理',
  handled: '已处理',
  in_progress: '处理中',
  resolved: '已解决',
  ignored: '已忽略',
  product_bug: '产品缺陷',
  test_script: '脚本问题',
  environment: '测试环境',
  flaky: '偶发抖动',
  infra: '基础设施',
  other: '其他原因',
  unknown: '未知',
}

function resolveTone(key: string): 'success' | 'danger' | 'warning' | 'info' | 'neutral' {
  if (['completed', 'passed', 'success', 'succeeded', 'idle', 'online', 'handled', 'resolved'].includes(key)) return 'success'
  if (['failed', 'error', 'timeout', 'critical', 'deleting'].includes(key)) return 'danger'
  if (
    [
      'queued',
      'dispatched',
      'running',
      'preparing',
      'collecting',
      'aggregating',
      'busy',
      'starting',
      'waiting_ready',
      'preparing_template',
      'cloning',
      'configuring',
      'booting',
      'waiting_claim',
      'master',
      'collector',
      'allocated',
      'distributed',
      'in_progress',
    ].includes(key)
  ) {
    return 'info'
  }
  if (
    [
      'warning',
      'maintenance',
      'stopping',
      'suspended',
      'graceful_stopping',
      'pending_handle',
      'cancelling',
      'waiting_resources',
      'releasing',
      'skipped',
    ].includes(key)
  ) {
    return 'warning'
  }
  return 'neutral'
}

export function StatusBadge({ value, className }: { value?: string; className?: string }) {
  const key = String(value ?? '').toLowerCase()
  const tone = resolveTone(key)
  return (
    <Badge variant="outline" className={cn('status-badge', `status-${tone}`, className)}>
      {statusLabels[key] || value || '-'}
    </Badge>
  )
}
