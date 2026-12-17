import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Pencil, Plus, RotateCcw, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import type { Project } from '@/lib/types'
import { useAuth } from '@/app/auth'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'
import {
  ConfirmDialog,
  Editor,
  EmptyTableRow,
  IconButton,
  Page,
  TablePagination,
  safeHref,
} from '@/shared/legacy-ui'

const PROJECT_TYPE_OPTIONS = ['UI', 'Web', '接口', '性能'] as const

export default function ProjectsPage() {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/projects')
  const canUpdate = can('put/api/v1/projects/{id}')
  const canDelete = can('delete/api/v1/projects/{id}')

  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: credentials = [] } = useQuery({
    queryKey: ['git-credentials'],
    queryFn: api.listGitCredentials,
    enabled: can('get/api/v1/git-credentials'),
  })

  // 顶部筛选状态（对齐老版 TestX：项目名称 / 项目类型 / 测试框架）
  const [filterName, setFilterName] = useState('')
  const [filterType, setFilterType] = useState('__all__')
  const [filterFramework, setFilterFramework] = useState('__all__')
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useState(10)

  // 新建 / 编辑弹窗状态
  const [editorOpen, setEditorOpen] = useState(false)
  const [editing, setEditing] = useState<Project | null>(null)
  const [deleting, setDeleting] = useState<Project | null>(null)

  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [repository, setRepository] = useState('')
  const [projectTypes, setProjectTypes] = useState<string[]>([])
  const [frameworkName, setFrameworkName] = useState('markrunner')
  const [automationCoverage, setAutomationCoverage] = useState(0)
  const [supportDistributed, setSupportDistributed] = useState(false)
  const [requireFailureHandling, setRequireFailureHandling] = useState(true)
  const [machineCodes, setMachineCodes] = useState('')
  const [gitCredentialId, setGitCredentialId] = useState('none')

  const frameworkDisplayMap = useMemo(
    () =>
      new Map(
        frameworks.map((item) => [item.name.toLowerCase(), item.display_name || item.name]),
      ),
    [frameworks],
  )

  const defaultFramework = useMemo(() => {
    const active = frameworks.filter((item) => item.is_active)
    return (
      active.find((item) => item.name.toLowerCase() === 'markrunner')?.name ||
      active[0]?.name ||
      frameworks[0]?.name ||
      'markrunner'
    )
  }, [frameworks])

  const selectedFw = useMemo(
    () => frameworks.find((f) => f.name.toLowerCase() === frameworkName.toLowerCase()),
    [frameworks, frameworkName],
  )
  const fwCanDist = Boolean(
    selectedFw?.capabilities.case_queue_distributed || selectedFw?.capabilities.custom_coordinator,
  )

  const openEditor = (row: Project | null) => {
    setEditing(row)
    if (row) {
      setName(row.name || '')
      setDescription(row.description || '')
      setRepository(row.repository || '')
      setProjectTypes(Array.isArray(row.project_types) ? row.project_types : [])
      setFrameworkName(row.framework_name || defaultFramework)
      setAutomationCoverage(Number(row.automation_coverage || 0))
      setSupportDistributed(Boolean(row.support_distributed))
      setRequireFailureHandling(row.require_failure_handling !== false)
      setMachineCodes((row.machine_codes || []).join(', '))
      setGitCredentialId(row.git_credential_id || 'none')
    } else {
      setName('')
      setDescription('')
      setRepository('')
      setProjectTypes([])
      setFrameworkName(defaultFramework)
      setAutomationCoverage(0)
      setSupportDistributed(false)
      setRequireFailureHandling(true)
      setMachineCodes('')
      setGitCredentialId('none')
    }
    setEditorOpen(true)
  }

  const toggleProjectType = (t: string, checked: boolean) => {
    setProjectTypes((prev) => (checked ? Array.from(new Set([...prev, t])) : prev.filter((item) => item !== t)))
  }

  const saveMutation = useMutation({
    mutationFn: () => {
      const payload: Omit<Project, 'id'> = {
        name: name.trim(),
        description: description.trim(),
        repository: repository.trim(),
        project_types: projectTypes,
        framework_name: frameworkName,
        automation_coverage: Math.min(100, Math.max(0, Number(automationCoverage) || 0)),
        support_distributed: fwCanDist && supportDistributed,
        require_failure_handling: requireFailureHandling,
        machine_codes: machineCodes
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        git_credential_id: gitCredentialId === 'none' ? undefined : gitCredentialId,
      }
      return editing ? api.updateProject(editing.id, payload) : api.createProject(payload)
    },
    onSuccess: () => {
      toast.success('保存成功')
      setEditorOpen(false)
      setEditing(null)
      void qc.invalidateQueries({ queryKey: ['projects'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const handleSave = () => {
    if (!name.trim()) {
      toast.error('请输入项目名称')
      return
    }
    if (!frameworkName.trim()) {
      toast.error('请选择测试框架')
      return
    }
    saveMutation.mutate()
  }

  const filtered = useMemo(() => {
    const q = filterName.trim().toLowerCase()
    return projects.filter((p) => {
      if (q && !p.name.toLowerCase().includes(q) && !(p.description || '').toLowerCase().includes(q)) {
        return false
      }
      if (filterType !== '__all__' && !(p.project_types || []).includes(filterType)) {
        return false
      }
      if (filterFramework !== '__all__' && p.framework_name.toLowerCase() !== filterFramework.toLowerCase()) {
        return false
      }
      return true
    })
  }, [projects, filterName, filterType, filterFramework])

  const hasFilters = Boolean(filterName.trim() || filterType !== '__all__' || filterFramework !== '__all__')
  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize))
  const currentPage = Math.min(page, totalPages)
  const pagedRows = filtered.slice((currentPage - 1) * pageSize, currentPage * pageSize)

  return (
    <Page
      title="项目管理"
      actions={
        canCreate && (
          <Button onClick={() => openEditor(null)}>
            <Plus data-icon="inline-start" />
            新建
          </Button>
        )
      }
    >
      <div className="filters">
        <Input
          className="filter-control"
          placeholder="项目名称"
          value={filterName}
          onChange={(e) => {
            setFilterName(e.target.value)
            setPage(1)
          }}
        />
        <div className="filter-control">
          <Select
            value={filterType}
            onValueChange={(v) => {
              setFilterType(v)
              setPage(1)
            }}
          >
            <SelectTrigger className="w-full">
              <SelectValue placeholder="项目类型" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="__all__">全部项目类型</SelectItem>
              {PROJECT_TYPE_OPTIONS.map((t) => (
                <SelectItem key={t} value={t}>
                  {t}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="filter-control">
          <Select
            value={filterFramework}
            onValueChange={(v) => {
              setFilterFramework(v)
              setPage(1)
            }}
          >
            <SelectTrigger className="w-full">
              <SelectValue placeholder="测试框架" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="__all__">全部测试框架</SelectItem>
              {frameworks.map((fw) => (
                <SelectItem key={fw.name} value={fw.name}>
                  {fw.is_active ? fw.display_name || fw.name : `${fw.display_name || fw.name}（已停用）`}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        {hasFilters && (
          <Button
            variant="ghost"
            size="sm"
            onClick={() => {
              setFilterName('')
              setFilterType('__all__')
              setFilterFramework('__all__')
              setPage(1)
            }}
          >
            <RotateCcw className="size-3.5" data-icon="inline-start" />
            重置
          </Button>
        )}
      </div>

      <div className="data-table">
        <div className="table-scroll">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>项目名称</TableHead>
                <TableHead>描述</TableHead>
                <TableHead>项目类型</TableHead>
                <TableHead>测试框架</TableHead>
                <TableHead>自动化覆盖率</TableHead>
                <TableHead>分布式</TableHead>
                <TableHead>失败处理</TableHead>
                <TableHead>代码仓库</TableHead>
                {(canUpdate || canDelete) && <TableHead className="w-28">操作</TableHead>}
              </TableRow>
            </TableHeader>
            <TableBody>
              {pagedRows.map((row) => {
                const fwKey = String(row.framework_name || 'markrunner').trim().toLowerCase()
                const repoHref = safeHref(row.repository)
                return (
                  <TableRow key={row.id}>
                    <TableCell className="font-medium">{row.name}</TableCell>
                    <TableCell>
                      <span className="block max-w-[200px] truncate text-muted-foreground" title={row.description || ''}>
                        {row.description || '-'}
                      </span>
                    </TableCell>
                    <TableCell>
                      {row.project_types?.length ? (
                        <div className="flex items-center gap-1 whitespace-nowrap">
                          {row.project_types.map((type) => (
                            <Badge variant="secondary" key={type}>
                              {type}
                            </Badge>
                          ))}
                        </div>
                      ) : (
                        <span className="text-muted-foreground">-</span>
                      )}
                    </TableCell>
                    <TableCell>
                      <Badge variant="outline">{frameworkDisplayMap.get(fwKey) || fwKey}</Badge>
                    </TableCell>
                    <TableCell className="tabular-nums">
                      {`${Number(row.automation_coverage || 0).toFixed(1)}%`}
                    </TableCell>
                    <TableCell>{row.support_distributed ? '支持' : '不支持'}</TableCell>
                    <TableCell>{row.require_failure_handling !== false ? '必填' : '可选'}</TableCell>
                    <TableCell>
                      {repoHref ? (
                        <a className="text-link" href={repoHref} target="_blank" rel="noreferrer">
                          仓库
                        </a>
                      ) : (
                        <span className="text-muted-foreground">-</span>
                      )}
                    </TableCell>
                    {(canUpdate || canDelete) && (
                      <TableCell>
                        <div className="flex items-center gap-1">
                          {canUpdate && (
                            <IconButton label="编辑" onClick={() => openEditor(row)}>
                              <Pencil className="size-4" />
                            </IconButton>
                          )}
                          {canDelete && (
                            <IconButton
                              label="删除"
                              className="text-destructive hover:text-destructive"
                              onClick={() => setDeleting(row)}
                            >
                              <Trash2 className="size-4" />
                            </IconButton>
                          )}
                        </div>
                      </TableCell>
                    )}
                  </TableRow>
                )
              })}
              {pagedRows.length === 0 && <EmptyTableRow colSpan={canUpdate || canDelete ? 9 : 8} />}
            </TableBody>
          </Table>
        </div>
        {filtered.length > 0 && (
          <TablePagination
            total={filtered.length}
            page={currentPage}
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(size) => {
              setPageSize(size)
              setPage(1)
            }}
          />
        )}
      </div>

      <Editor
        open={editorOpen}
        onOpenChange={(open) => {
          setEditorOpen(open)
          if (!open) setEditing(null)
        }}
        title={editing ? '编辑项目' : '新建项目'}
      >
        <div className="space-y-4 py-1">
          <div className="space-y-1.5">
            <Label>
              项目名称 <span className="text-destructive">*</span>
            </Label>
            <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="请输入项目名称" />
          </div>

          <div className="space-y-1.5">
            <Label>项目描述</Label>
            <Textarea
              rows={2}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              placeholder="可选"
            />
          </div>

          <div className="space-y-1.5">
            <Label>代码仓库</Label>
            <Input
              value={repository}
              onChange={(e) => setRepository(e.target.value)}
              placeholder="http://git.internal/qa/repo.git"
            />
          </div>

          <div className="space-y-1.5">
            <Label>项目类型</Label>
            <div className="flex flex-wrap gap-2">
              {PROJECT_TYPE_OPTIONS.map((type) => {
                const checked = projectTypes.includes(type)
                return (
                  <label
                    key={type}
                    className={`inline-flex cursor-pointer items-center gap-1.5 rounded-md border px-2.5 py-1.5 text-xs transition-colors ${
                      checked ? 'border-primary bg-primary/10 text-primary' : 'bg-background hover:bg-muted/50'
                    }`}
                  >
                    <Checkbox checked={checked} onCheckedChange={(v) => toggleProjectType(type, Boolean(v))} />
                    <span>{type}</span>
                  </label>
                )
              })}
            </div>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1.5">
              <Label>
                测试框架 <span className="text-destructive">*</span>
              </Label>
              <Select value={frameworkName} onValueChange={setFrameworkName}>
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="请选择测试框架" />
                </SelectTrigger>
                <SelectContent>
                  {frameworks.map((fw) => (
                    <SelectItem key={fw.name} value={fw.name}>
                      {fw.is_active ? fw.display_name || fw.name : `${fw.display_name || fw.name}（已停用）`}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="space-y-1.5">
              <Label>自动化覆盖率 (%)</Label>
              <Input
                type="number"
                min={0}
                max={100}
                step="0.1"
                value={automationCoverage}
                onChange={(e) => setAutomationCoverage(Number(e.target.value) || 0)}
              />
            </div>
          </div>

          <div className="flex items-center justify-between rounded-lg border px-3 py-2">
            <span className="inline-flex items-center gap-1.5 text-sm font-medium">
              支持分布式执行
              <HelpTip
                content={
                  fwCanDist
                    ? '开启后允许该项目的任务指定并行机数并启用多机动态分片调度。'
                    : '当前所选测试框架未声明分布式能力，需先在框架管理中开启对应能力。'
                }
              />
            </span>
            <Switch
              checked={fwCanDist && supportDistributed}
              disabled={!fwCanDist}
              onCheckedChange={setSupportDistributed}
            />
          </div>

          <div className="flex items-center justify-between rounded-lg border px-3 py-2">
            <span className="text-sm font-medium">要求填写失败分析</span>
            <Switch checked={requireFailureHandling} onCheckedChange={setRequireFailureHandling} />
          </div>

          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                绑定机器池
                <HelpTip content="填写允许运行本项目的机器码（英文逗号分隔）；未关联任何项目的测试机不会承接测试任务，也可在「测试机器」页面双向勾选关联。" />
              </Label>
              <Input
                value={machineCodes}
                onChange={(e) => setMachineCodes(e.target.value)}
                placeholder="输入机器码，英文逗号分隔"
              />
            </div>

            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                Git 凭据
                <HelpTip content="可显式绑定一条加密 Git 凭据；不绑定时按仓库域名自动匹配。" />
              </Label>
              <Select value={gitCredentialId} onValueChange={setGitCredentialId}>
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="自动匹配" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="none">按域名自动匹配</SelectItem>
                  {credentials.map((c) => (
                    <SelectItem key={c.id} value={c.id}>
                      {c.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="outline" onClick={() => setEditorOpen(false)}>
              取消
            </Button>
            <Button type="button" onClick={handleSave} disabled={saveMutation.isPending}>
              {saveMutation.isPending ? '保存中...' : '保存'}
            </Button>
          </div>
        </div>
      </Editor>

      <ConfirmDialog
        value={
          deleting
            ? {
                title: '删除项目',
                description: `确认删除“${deleting.name}”？此操作无法撤销。`,
              }
            : null
        }
        onClose={() => setDeleting(null)}
        onConfirm={async () => {
          if (!deleting) return
          await api.deleteProject(deleting.id)
          toast.success('已删除')
          void qc.invalidateQueries({ queryKey: ['projects'] })
        }}
      />
    </Page>
  )
}
