import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import type { Machine, Project } from '@/lib/types'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'

export function BatchEditMachinesDialog({
  machines,
  projects,
  open,
  onOpenChange,
  onDone,
}: {
  machines: Machine[]
  projects: Project[]
  open: boolean
  onOpenChange: (v: boolean) => void
  onDone: () => void
}) {
  const qc = useQueryClient()
  const [projectMode, setProjectMode] = useState<'keep' | 'append' | 'remove' | 'replace'>('keep')
  const [projectIDs, setProjectIDs] = useState<string[]>([])
  const [policy, setPolicy] = useState('__keep__')

  const mutation = useMutation({
    mutationFn: () =>
      api.batchEditMachines({
        machine_codes: machines.map((m) => m.machine_code),
        project_mode: projectMode,
        project_ids: projectIDs,
        hci_power_policy: policy === '__keep__' ? '' : policy,
      }),
    onSuccess: (items) => {
      const okCount = items.filter((i) => i.ok).length
      const failCount = items.length - okCount
      toast.success(`批量更新完成：成功 ${okCount} 台${failCount > 0 ? `，失败 ${failCount} 台` : ''}`)
      void qc.invalidateQueries({ queryKey: ['machines'] })
      void qc.invalidateQueries({ queryKey: ['projects'] })
      onOpenChange(false)
      onDone()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const toggleProject = (pid: string) => {
    setProjectIDs((prev) => (prev.includes(pid) ? prev.filter((id) => id !== pid) : [...prev, pid]))
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>批量编辑测试机（已选 {machines.length} 台）</DialogTitle>
        </DialogHeader>
        <div className="space-y-4 py-2">
          <div className="space-y-1.5">
            <Label>项目归属变更方式</Label>
            <Select value={projectMode} onValueChange={(v) => setProjectMode(v as 'keep' | 'append' | 'remove' | 'replace')}>
              <SelectTrigger>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="keep">保持不变</SelectItem>
                <SelectItem value="append">追加所选项目</SelectItem>
                <SelectItem value="remove">移除所选项目</SelectItem>
                <SelectItem value="replace">覆盖替换为所选项目</SelectItem>
              </SelectContent>
            </Select>
          </div>

          {projectMode !== 'keep' && (
            <div className="grid max-h-40 grid-cols-2 gap-1.5 overflow-y-auto rounded-lg border p-2.5">
              {projects.map((p) => (
                <label key={p.id} className="flex cursor-pointer items-center gap-2 text-xs">
                  <Checkbox checked={projectIDs.includes(p.id)} onCheckedChange={() => toggleProject(p.id)} />
                  <span className="truncate">{p.name}</span>
                </label>
              ))}
            </div>
          )}

          <div className="space-y-1.5">
            <Label>超融合电源策略</Label>
            <Select value={policy} onValueChange={setPolicy}>
              <SelectTrigger>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="__keep__">保持不变</SelectItem>
                <SelectItem value="elastic">弹性调度 (elastic)</SelectItem>
                <SelectItem value="always_on">常驻保护 (always_on)</SelectItem>
                <SelectItem value="manual">仅手动控制 (manual)</SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            取消
          </Button>
          <Button onClick={() => mutation.mutate()} disabled={mutation.isPending}>
            {mutation.isPending ? '提交中...' : '应用批量修改'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
