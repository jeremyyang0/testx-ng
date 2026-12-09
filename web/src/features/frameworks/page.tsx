import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Plus, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { Framework } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

export default function FrameworksPage() {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/frameworks')
  const canDelete = can('delete/api/v1/frameworks/{name}')
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const [open, setOpen] = useState(false)
  const [name, setName] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [description, setDescription] = useState('')
  const [caseResults, setCaseResults] = useState(true)
  const [caseRetry, setCaseRetry] = useState(true)
  const [distributed, setDistributed] = useState(true)
  const [shardArtifacts, setShardArtifacts] = useState(false)
  const [reportLink, setReportLink] = useState(true)
  const [setupCmd, setSetupCmd] = useState('')
  const [collectCmd, setCollectCmd] = useState('pytest --collect-only --testx-collect')
  const [runCmd, setRunCmd] = useState('pytest -q')
  const [aggCmd, setAggCmd] = useState('')

  const createMutation = useMutation({
    mutationFn: () => {
      const payload: Framework = {
        name: name.trim(),
        display_name: displayName.trim() || name.trim(),
        description: description.trim(),
        is_active: true,
        capabilities: {
          case_results: caseResults,
          case_retry: caseResults && caseRetry,
          report_link: reportLink,
          case_queue_distributed: caseResults && distributed,
          shard_artifacts: shardArtifacts,
          custom_coordinator: false,
        },
        execution_spec: {
          shell: 'auto',
          workdir: '.',
          setup: setupCmd.trim() ? { default: setupCmd.trim() } : undefined,
          commands: {
            collect: collectCmd.trim() ? { default: collectCmd.trim() } : undefined,
            run: { default: runCmd.trim() },
            aggregate: aggCmd.trim() ? { default: aggCmd.trim() } : undefined,
          },
        },
      }
      return api.createFramework(payload)
    },
    onSuccess: () => {
      toast.success('框架注册成功')
      setOpen(false)
      setName('')
      setDisplayName('')
      void qc.invalidateQueries({ queryKey: ['frameworks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (fwName: string) => api.deleteFramework(fwName),
    onSuccess: () => {
      toast.success('框架已删除')
      void qc.invalidateQueries({ queryKey: ['frameworks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">框架管理</h1>
        <Dialog open={open} onOpenChange={setOpen}>
          {canCreate && (
            <DialogTrigger asChild>
              <Button>
                <Plus className="mr-1.5 size-4" /> 注册框架
              </Button>
            </DialogTrigger>
          )}
          <DialogContent className="max-w-xl">
            <DialogHeader>
              <DialogTitle>注册新测试框架</DialogTitle>
            </DialogHeader>
            <div className="space-y-3 py-2">
              <div className="grid grid-cols-2 gap-3">
                <div className="space-y-1.5">
                  <Label>唯一标识 (name)</Label>
                  <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="pytest" />
                </div>
                <div className="space-y-1.5">
                  <Label>展示名称</Label>
                  <Input value={displayName} onChange={(e) => setDisplayName(e.target.value)} placeholder="Pytest (Open Run)" />
                </div>
              </div>
              <div className="space-y-1.5">
                <Label>简介</Label>
                <Input value={description} onChange={(e) => setDescription(e.target.value)} />
              </div>
              <div className="grid grid-cols-2 gap-2 rounded-lg border p-3 text-sm">
                <label className="flex items-center justify-between">
                  <span>用例明细 (case_results)</span>
                  <Switch checked={caseResults} onCheckedChange={setCaseResults} />
                </label>
                <label className="flex items-center justify-between">
                  <span>选中重跑 (case_retry)</span>
                  <Switch checked={caseResults && caseRetry} disabled={!caseResults} onCheckedChange={setCaseRetry} />
                </label>
                <label className="flex items-center justify-between">
                  <span>原生分片队列 (xrun)</span>
                  <Switch checked={caseResults && distributed} disabled={!caseResults} onCheckedChange={setDistributed} />
                </label>
                <label className="flex items-center justify-between">
                  <span>分片产物聚合 (shards)</span>
                  <Switch checked={shardArtifacts} onCheckedChange={setShardArtifacts} />
                </label>
                <label className="flex items-center justify-between">
                  <span>报告外链/托管 (report_link)</span>
                  <Switch checked={reportLink} onCheckedChange={setReportLink} />
                </label>
              </div>
              <div className="space-y-1.5">
                <Label>Setup 命令（可选）</Label>
                <Input value={setupCmd} onChange={(e) => setSetupCmd(e.target.value)} className="font-mono text-xs" />
              </div>
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  Collect 命令
                  <HelpTip content="开启原生分片队列时，首台机器先执行此命令收集用例并注册到平台队列，随后多台机器并发认领执行。" />
                </Label>
                <Input value={collectCmd} onChange={(e) => setCollectCmd(e.target.value)} className="font-mono text-xs" />
              </div>
              <div className="space-y-1.5">
                <Label>Run 核心执行命令</Label>
                <Input value={runCmd} onChange={(e) => setRunCmd(e.target.value)} className="font-mono text-xs" />
              </div>
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  Aggregate 聚合命令
                  <HelpTip content="开启分片产物聚合后，所有执行节点结束时平台自动调度 1 台空闲机执行该命令汇总多机 Allure / Playwright 报告。" />
                </Label>
                <Input
                  value={aggCmd}
                  onChange={(e) => setAggCmd(e.target.value)}
                  className="font-mono text-xs"
                  placeholder="pytest-testx-aggregate-allure"
                />
              </div>
            </div>
            <DialogFooter>
              <Button variant="outline" onClick={() => setOpen(false)}>
                取消
              </Button>
              <Button onClick={() => createMutation.mutate()} disabled={createMutation.isPending}>
                注册
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-1.5 text-base">
            已注册框架（{frameworks.length}）
            <HelpTip content="框架声明的可选能力会自动决定项目配置校验、任务创建表单选项以及任务详情页展示内容。" />
          </CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>框架</TableHead>
                <TableHead>声明能力</TableHead>
                <TableHead>Run 命令配方</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {frameworks.map((fw) => (
                <TableRow key={fw.name}>
                  <TableCell>
                    <div className="font-medium">{fw.display_name}</div>
                    <div className="font-mono text-xs text-muted-foreground">{fw.name}</div>
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap gap-1">
                      {fw.capabilities.case_results && <Badge variant="secondary">case_results</Badge>}
                      {fw.capabilities.case_retry && <Badge variant="secondary">case_retry</Badge>}
                      {fw.capabilities.case_queue_distributed && <Badge variant="secondary">xrun_queue</Badge>}
                      {fw.capabilities.shard_artifacts && <Badge variant="secondary">shards</Badge>}
                      {fw.capabilities.report_link && <Badge variant="secondary">report_link</Badge>}
                    </div>
                  </TableCell>
                  <TableCell className="max-w-md truncate font-mono text-xs text-muted-foreground">
                    {fw.execution_spec?.commands?.run?.default ||
                      fw.execution_spec?.commands?.run?.windows ||
                      fw.execution_spec?.commands?.run?.linux ||
                      '-'}
                  </TableCell>
                  <TableCell className="text-right">
                    {canDelete && (
                      <Button
                        size="icon"
                        variant="ghost"
                        className="text-destructive hover:text-destructive"
                        onClick={() => deleteMutation.mutate(fw.name)}
                      >
                        <Trash2 className="size-4" />
                      </Button>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </CardContent>
      </Card>
    </div>
  )
}
