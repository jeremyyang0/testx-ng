import { useEffect, useMemo, useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { ChevronDown, ChevronRight, Search } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import type { BatchEditMachineResult, Machine, Project } from '@/lib/types'
import { cn } from '@/lib/utils'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetFooter, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { machineDisplayName } from './machine-utils'

export type BatchProjectMode = 'keep' | 'append' | 'remove' | 'replace'

const PROJECT_MODES: Array<{ value: BatchProjectMode; label: string; hint: string }> = [
  { value: 'keep', label: '不修改项目', hint: '保持每台机器当前关联的项目不变。' },
  { value: 'append', label: '追加项目', hint: '将所选项目追加到各机器已有项目列表，不会移除原有项目。' },
  { value: 'remove', label: '移除项目', hint: '仅从各机器中取消关联所选项目，其余项目保持不变。' },
  { value: 'replace', label: '覆盖替换', hint: '所有选中机器的关联项目将统一替换为下方选择（留空将清空）。' },
]

const POLICY_LABELS: Record<string, string> = {
  elastic: '弹性调度 (elastic)',
  always_on: '常驻保护 (always_on)',
  manual: '仅手动控制 (manual)',
  unmanaged: '未托管 (unmanaged)',
}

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
  const [projectMode, setProjectMode] = useState<BatchProjectMode>('keep')
  const [projectIDs, setProjectIDs] = useState<string[]>([])
  const [projectSearch, setProjectSearch] = useState('')
  const [advancedOpen, setAdvancedOpen] = useState(false)

  const [editPolicy, setEditPolicy] = useState(false)
  const [policy, setPolicy] = useState('elastic')

  const [editNameLocked, setEditNameLocked] = useState(false)
  const [nameLocked, setNameLocked] = useState(true)

  const [editDescription, setEditDescription] = useState(false)
  const [description, setDescription] = useState('')

  const [validationError, setValidationError] = useState<string | null>(null)
  const [outcomes, setOutcomes] = useState<BatchEditMachineResult[] | null>(null)

  useEffect(() => {
    if (open) {
      setProjectMode('keep')
      setProjectIDs([])
      setProjectSearch('')
      setAdvancedOpen(false)
      setEditPolicy(false)
      setPolicy('elastic')
      setEditNameLocked(false)
      setNameLocked(true)
      setEditDescription(false)
      setDescription('')
      setValidationError(null)
      setOutcomes(null)
    }
  }, [open])

  const enabledAdvancedCount = [editPolicy, editNameLocked, editDescription].filter(Boolean).length
  const hasAnyChange = projectMode !== 'keep' || enabledAdvancedCount > 0

  const summaryItems = useMemo(() => {
    const items: string[] = []
    if (projectMode === 'append') items.push(`追加 ${projectIDs.length} 个项目`)
    else if (projectMode === 'remove') items.push(`移除 ${projectIDs.length} 个项目`)
    else if (projectMode === 'replace') {
      items.push(projectIDs.length ? `覆盖为 ${projectIDs.length} 个项目` : '清空关联项目')
    }
    if (editPolicy) items.push(`超融合电源策略=${POLICY_LABELS[policy] || policy}`)
    if (editNameLocked) items.push(`锁定展示名=${nameLocked ? '开启' : '关闭'}`)
    if (editDescription) items.push(`备注=${description.trim() || '(清空)'}`)
    return items
  }, [projectMode, projectIDs.length, editPolicy, policy, editNameLocked, nameLocked, editDescription, description])

  const filteredProjects = useMemo(() => {
    const kw = projectSearch.trim().toLowerCase()
    if (!kw) return projects
    return projects.filter((p) => p.name.toLowerCase().includes(kw))
  }, [projects, projectSearch])

  const activeModeMeta = PROJECT_MODES.find((m) => m.value === projectMode) || PROJECT_MODES[0]
  const visibleMachines = machines.slice(0, 8)
  const overflowMachines = machines.slice(8)

  const validate = (): string | null => {
    if (!hasAnyChange) return '请至少选择一项需要批量修改的配置'
    if ((projectMode === 'append' || projectMode === 'remove') && projectIDs.length === 0) {
      return projectMode === 'append' ? '请选择至少一个要追加的项目' : '请选择至少一个要移除的项目'
    }
    return null
  }

  const mutation = useMutation({
    mutationFn: () =>
      api.batchEditMachines({
        machine_codes: machines.map((m) => m.machine_code),
        project_mode: projectMode,
        project_ids: projectIDs,
        hci_power_policy: editPolicy ? policy : '',
        ...(editDescription ? { description } : {}),
        ...(editNameLocked ? { hci_name_locked: nameLocked } : {}),
      }),
    onSuccess: (items) => {
      const okCount = items.filter((i) => i.ok).length
      const failCount = items.length - okCount
      void qc.invalidateQueries({ queryKey: ['machines'] })
      void qc.invalidateQueries({ queryKey: ['projects'] })
      if (failCount === 0) {
        toast.success(`已批量更新 ${okCount} 台机器的配置`)
        onOpenChange(false)
        onDone()
      } else {
        toast.warning(`批量更新完成：成功 ${okCount} 台，失败 ${failCount} 台`)
        setOutcomes(items)
        onDone()
      }
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    const err = validate()
    setValidationError(err)
    if (err) return
    mutation.mutate()
  }

  const toggleProject = (pid: string, checked: boolean) => {
    setProjectIDs((prev) => (checked ? [...new Set([...prev, pid])] : prev.filter((id) => id !== pid)))
    setValidationError(null)
  }

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent className="flex w-full flex-col sm:max-w-2xl data-[side=right]:sm:max-w-2xl">
        <SheetHeader>
          <SheetTitle>
            {outcomes ? '批量编辑结果明细' : `批量编辑 · ${machines.length} 台机器`}
          </SheetTitle>
        </SheetHeader>

        {outcomes ? (
          <>
            <div className="min-h-0 flex-1 overflow-auto rounded-lg border">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>机器</TableHead>
                    <TableHead>IP</TableHead>
                    <TableHead>结果</TableHead>
                    <TableHead>说明</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {outcomes.map((item) => (
                    <TableRow key={item.machine_code}>
                      <TableCell className="text-xs font-medium">
                        {item.name || item.machine_code}
                      </TableCell>
                      <TableCell className="font-mono text-xs text-muted-foreground">
                        {item.advertise_host || '-'}
                      </TableCell>
                      <TableCell>
                        <Badge variant={item.ok ? 'secondary' : 'destructive'} className="text-[11px]">
                          {item.ok ? '已更新' : '失败'}
                        </Badge>
                      </TableCell>
                      <TableCell className="text-xs text-muted-foreground">
                        {item.ok ? '配置已生效' : item.error || '更新失败'}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
            <SheetFooter className="-mx-6 -mb-6 border-t px-6 py-4">
              <Button variant="outline" onClick={() => setOutcomes(null)}>
                继续调整
              </Button>
              <Button onClick={() => onOpenChange(false)}>关闭</Button>
            </SheetFooter>
          </>
        ) : (
          <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col gap-4 overflow-hidden">
            <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-0.5 py-0.5">
              {/* 目标机器预览区（对齐老版前 8 台 + Tooltip 溢出展示） */}
              <div className="space-y-2 rounded-lg border bg-muted/35 p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                  <span className="font-medium text-foreground">目标机器（共 {machines.length} 台）</span>
                  <Badge variant="outline" className="font-normal text-muted-foreground">
                    系统与主机名由 Agent 自动同步 · 只读
                  </Badge>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {visibleMachines.map((m) => (
                    <Badge key={m.machine_code} variant="secondary" className="font-normal">
                      {machineDisplayName(m)}
                      {m.os_type ? ` · ${m.os_type}` : ''}
                    </Badge>
                  ))}
                  {overflowMachines.length > 0 && (
                    <Tooltip disableHoverableContent>
                      <TooltipTrigger asChild>
                        <Badge variant="outline" className="cursor-default font-normal text-muted-foreground">
                          +{overflowMachines.length} 台
                        </Badge>
                      </TooltipTrigger>
                      <TooltipContent className="max-w-72">
                        {overflowMachines.map((m) => machineDisplayName(m)).join('、')}
                      </TooltipContent>
                    </Tooltip>
                  )}
                </div>
              </div>

              {/* 区块 1：支持的项目（4 种模式按钮 + 全选/清空 + 搜索 + 卡片复选） */}
              <div className="space-y-3 rounded-lg border p-4">
                <div className="space-y-1">
                  <div className="text-sm font-medium">支持的项目</div>
                  <div className="text-xs text-muted-foreground">选择对选中机器的项目关联执行哪种批量变更操作。</div>
                </div>
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-4" role="group" aria-label="项目批量操作方式">
                  {PROJECT_MODES.map((mode) => {
                    const active = projectMode === mode.value
                    return (
                      <button
                        key={mode.value}
                        type="button"
                        aria-pressed={active}
                        disabled={mutation.isPending}
                        onClick={() => {
                          setProjectMode(mode.value)
                          setValidationError(null)
                        }}
                        className={cn(
                          'rounded-lg border px-2.5 py-2 text-xs font-medium transition-colors',
                          active
                            ? 'border-primary bg-primary/10 text-primary'
                            : 'bg-card text-muted-foreground hover:border-primary/40 hover:text-foreground',
                        )}
                      >
                        {mode.label}
                      </button>
                    )
                  })}
                </div>
                <div className="text-xs text-muted-foreground">{activeModeMeta.hint}</div>

                {projectMode !== 'keep' && (
                  <div className="space-y-2 pt-1">
                    <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                      <span className="font-medium text-foreground">
                        目标项目（已选 {projectIDs.length} / {projects.length}）
                      </span>
                      {projects.length > 0 && (
                        <div className="flex items-center gap-2">
                          <button
                            type="button"
                            disabled={mutation.isPending}
                            onClick={() => {
                              setProjectIDs(projects.map((p) => p.id))
                              setValidationError(null)
                            }}
                            className="text-primary hover:underline"
                          >
                            全选项目
                          </button>
                          {projectIDs.length > 0 && (
                            <button
                              type="button"
                              disabled={mutation.isPending}
                              onClick={() => {
                                setProjectIDs([])
                                setValidationError(null)
                              }}
                              className="text-muted-foreground hover:text-foreground hover:underline"
                            >
                              清空
                            </button>
                          )}
                        </div>
                      )}
                    </div>

                    {projects.length > 6 && (
                      <div className="relative">
                        <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                        <Input
                          value={projectSearch}
                          onChange={(e) => setProjectSearch(e.target.value)}
                          placeholder="搜索项目..."
                          aria-label="搜索目标项目"
                          className="h-8 pl-8 text-xs"
                          disabled={mutation.isPending}
                        />
                      </div>
                    )}

                    <div className="grid max-h-52 grid-cols-1 gap-2 overflow-y-auto pr-0.5 sm:grid-cols-2">
                      {filteredProjects.map((p) => {
                        const checked = projectIDs.includes(p.id)
                        return (
                          <label
                            key={p.id}
                            className={cn(
                              'flex cursor-pointer items-center justify-between gap-2 rounded-lg border px-3 py-2 text-xs transition-colors',
                              checked ? 'border-primary bg-primary/5 font-medium text-foreground' : 'hover:bg-muted/50',
                            )}
                          >
                            <span className="flex min-w-0 items-center gap-2">
                              <Checkbox
                                checked={checked}
                                disabled={mutation.isPending}
                                onCheckedChange={(next) => toggleProject(p.id, Boolean(next))}
                              />
                              <span className="truncate" title={p.name}>
                                {p.name}
                              </span>
                            </span>
                            {checked && <span className="shrink-0 text-primary">已选</span>}
                          </label>
                        )
                      })}
                      {filteredProjects.length === 0 && (
                        <div className="col-span-full py-4 text-center text-xs text-muted-foreground">
                          没有匹配的项目
                        </div>
                      )}
                    </div>
                  </div>
                )}
              </div>

              {/* 区块 2：高级配置（按项勾选生效，未勾选保持原值） */}
              <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen} className="rounded-lg border p-3.5">
                <CollapsibleTrigger asChild>
                  <Button type="button" variant="ghost" size="sm" className="w-full justify-between px-1">
                    <span className="flex items-center gap-2">
                      <span>高级配置（按项勾选生效，未勾选保持原值）</span>
                      {enabledAdvancedCount > 0 && (
                        <Badge variant="default" className="px-1.5 py-0 text-xs font-normal">
                          已启用 {enabledAdvancedCount} 项
                        </Badge>
                      )}
                    </span>
                    {advancedOpen ? <ChevronDown className="size-4" /> : <ChevronRight className="size-4" />}
                  </Button>
                </CollapsibleTrigger>
                <CollapsibleContent className="space-y-4 pt-4">
                  <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                    <div className="space-y-2">
                      <label className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium">
                        <Checkbox
                          checked={editPolicy}
                          disabled={mutation.isPending}
                          onCheckedChange={(v) => {
                            setEditPolicy(Boolean(v))
                            setValidationError(null)
                          }}
                        />
                        <span>超融合电源策略</span>
                      </label>
                      {editPolicy && (
                        <Select value={policy} onValueChange={setPolicy} disabled={mutation.isPending}>
                          <SelectTrigger className="h-9 text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value="elastic">弹性调度 (elastic)</SelectItem>
                            <SelectItem value="always_on">常驻保护 (always_on)</SelectItem>
                            <SelectItem value="manual">仅手动控制 (manual)</SelectItem>
                            <SelectItem value="unmanaged">未托管 (unmanaged)</SelectItem>
                          </SelectContent>
                        </Select>
                      )}
                    </div>

                    <div className="space-y-2">
                      <label className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium">
                        <Checkbox
                          checked={editNameLocked}
                          disabled={mutation.isPending}
                          onCheckedChange={(v) => {
                            setEditNameLocked(Boolean(v))
                            setValidationError(null)
                          }}
                        />
                        <span>锁定展示名</span>
                      </label>
                      {editNameLocked && (
                        <div className="flex h-9 items-center justify-between rounded-md border px-3 text-xs">
                          <Label className="text-xs font-normal text-muted-foreground">
                            {nameLocked ? '开启（阻止心跳覆盖）' : '关闭（随主机名同步）'}
                          </Label>
                          <Switch checked={nameLocked} onCheckedChange={setNameLocked} disabled={mutation.isPending} />
                        </div>
                      )}
                    </div>
                  </div>

                  <div className="space-y-2">
                    <label className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium">
                      <Checkbox
                        checked={editDescription}
                        disabled={mutation.isPending}
                        onCheckedChange={(v) => {
                          setEditDescription(Boolean(v))
                          setValidationError(null)
                        }}
                      />
                      <span>统一设置备注</span>
                    </label>
                    {editDescription && (
                      <Input
                        value={description}
                        onChange={(e) => setDescription(e.target.value)}
                        placeholder="输入备注内容（留空将清空所选机器备注）"
                        className="h-9 text-xs"
                        disabled={mutation.isPending}
                      />
                    )}
                  </div>
                </CollapsibleContent>
              </Collapsible>

              {/* 变更摘要与校验提示 */}
              <div className="rounded-lg border bg-muted/25 px-3.5 py-2.5 text-xs">
                {validationError ? (
                  <span role="alert" className="font-medium text-destructive">
                    {validationError}
                  </span>
                ) : summaryItems.length > 0 ? (
                  <span className="text-foreground">
                    即将应用于 <strong>{machines.length}</strong> 台机器：{summaryItems.join('；')}
                  </span>
                ) : (
                  <span className="text-muted-foreground">
                    请选择要批量修改的项目操作或勾选需要统一覆盖的高级配置项。
                  </span>
                )}
              </div>
            </div>

            <SheetFooter className="-mx-6 -mb-6 border-t px-6 py-4">
              <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
                取消
              </Button>
              <Button type="submit" disabled={!hasAnyChange || mutation.isPending}>
                {mutation.isPending ? '提交中...' : '应用批量修改'}
              </Button>
            </SheetFooter>
          </form>
        )}
      </SheetContent>
    </Sheet>
  )
}
