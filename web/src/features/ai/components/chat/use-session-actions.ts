import { useCallback, useEffect, useMemo, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { aiApi, authBlobUrl } from '../../api'
import {
  normalizePermissionMode,
  resolveThinkingForModel,
  type ThinkingLevelKey,
} from '../../thinking'
import type { AiModelRecord, AiSessionRecord, PermissionMode } from '../../types'

export function useSessionActions({
  sessionId,
  sessionDetail,
  activeLeafId,
  models,
  defaultModelId,
  defaultThinking,
  defaultPermissionMode,
  running,
  archived,
  isDock,
  onSelectSession,
  setInput,
}: {
  sessionId: string | null
  sessionDetail?: AiSessionRecord | null
  activeLeafId?: string | null
  models: AiModelRecord[]
  defaultModelId?: string | null
  defaultThinking?: string
  defaultPermissionMode?: PermissionMode
  running: boolean
  archived: boolean
  isDock: boolean
  onSelectSession?: (id: string) => void
  setInput: (next: string | ((prev: string) => string)) => void
}) {
  const navigate = useNavigate()
  const qc = useQueryClient()

  const [modelId, setModelId] = useState<string>(defaultModelId || '')
  const [thinkingLevel, setThinkingLevel] = useState<string>(defaultThinking || 'medium')
  const [permissionMode, setPermissionMode] = useState<PermissionMode>(
    normalizePermissionMode(defaultPermissionMode),
  )
  const [targetMachineCode, setTargetMachineCode] = useState<string | null>(
    sessionDetail?.target_machine_code ?? null,
  )
  const [targetWorkDir, setTargetWorkDir] = useState<string | null>(
    sessionDetail?.target_work_dir ?? null,
  )
  const [patchingTarget, setPatchingTarget] = useState(false)
  const [compacting, setCompacting] = useState(false)

  useEffect(() => {
    if (!sessionDetail) return
    if (sessionDetail.model_id) setModelId(sessionDetail.model_id)
    if (sessionDetail.thinking_level) setThinkingLevel(sessionDetail.thinking_level)
    if (sessionDetail.permission_mode) {
      setPermissionMode(normalizePermissionMode(sessionDetail.permission_mode))
    }
    setTargetMachineCode(sessionDetail.target_machine_code ?? null)
    setTargetWorkDir(sessionDetail.target_machine_code ? (sessionDetail.target_work_dir ?? null) : null)
  }, [sessionDetail])

  const effectiveModelId = useMemo(() => {
    if (modelId && models.some((m) => m.id === modelId)) return modelId
    if (defaultModelId && models.some((m) => m.id === defaultModelId)) return defaultModelId
    return models.find((m) => m.is_default)?.id || models[0]?.id || ''
  }, [modelId, defaultModelId, models])

  const effectiveModel = useMemo(
    () => models.find((m) => m.id === effectiveModelId) ?? null,
    [models, effectiveModelId],
  )
  const effectiveModelName = effectiveModel?.name || '系统默认模型'
  const effectiveThinking: ThinkingLevelKey = useMemo(
    () => resolveThinkingForModel(thinkingLevel, effectiveModel),
    [thinkingLevel, effectiveModel],
  )

  const handlePatchConfig = useCallback(
    async (patch: {
      model_id?: string
      thinking_level?: string
      permission_mode?: PermissionMode
      target_machine_code?: string | null
      target_work_dir?: string | null
    }) => {
      const prevMachine = targetMachineCode
      const prevWorkDir = targetWorkDir
      const nextPatch: {
        model_id?: string
        thinking_level?: string
        permission_mode?: PermissionMode
        target_machine_code?: string
        target_work_dir?: string
      } = {}
      if (patch.model_id !== undefined) {
        nextPatch.model_id = patch.model_id
        setModelId(patch.model_id)
        const targetModel = models.find((m) => m.id === patch.model_id)
        if (targetModel && patch.thinking_level === undefined) {
          const resolved = resolveThinkingForModel(thinkingLevel, targetModel)
          setThinkingLevel(resolved)
          nextPatch.thinking_level = resolved
        }
      }
      if (patch.thinking_level !== undefined) {
        nextPatch.thinking_level = patch.thinking_level
        setThinkingLevel(patch.thinking_level)
      }
      if (patch.permission_mode !== undefined) {
        nextPatch.permission_mode = patch.permission_mode
        setPermissionMode(patch.permission_mode)
      }
      if (patch.target_machine_code !== undefined) {
        const cleanCode = patch.target_machine_code?.trim() || null
        setTargetMachineCode(cleanCode)
        nextPatch.target_machine_code = cleanCode ?? ''
        if (!cleanCode) {
          setTargetWorkDir(null)
          nextPatch.target_work_dir = ''
        }
      }
      if (patch.target_work_dir !== undefined) {
        const effectiveMachine =
          patch.target_machine_code !== undefined
            ? patch.target_machine_code?.trim() || null
            : targetMachineCode
        const cleanDir = effectiveMachine ? patch.target_work_dir?.trim() || null : null
        setTargetWorkDir(cleanDir)
        nextPatch.target_work_dir = cleanDir ?? ''
      }
      const isTargetChange =
        patch.target_machine_code !== undefined || patch.target_work_dir !== undefined
      if (sessionId && !running && !archived) {
        if (isTargetChange) setPatchingTarget(true)
        try {
          await aiApi.patchSession(sessionId, nextPatch)
          await qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
          void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
        } catch (e) {
          if (isTargetChange) {
            setTargetMachineCode(prevMachine)
            setTargetWorkDir(prevWorkDir)
          }
          toast.error((e as Error).message)
        } finally {
          if (isTargetChange) setPatchingTarget(false)
        }
      }
    },
    [models, thinkingLevel, targetMachineCode, targetWorkDir, sessionId, running, archived, qc],
  )

  const handleCompact = useCallback(async () => {
    if (!sessionId || running || compacting) return
    setCompacting(true)
    const tid = toast.loading('正在压缩较早的会话上下文…')
    try {
      const res = await aiApi.compactSession(sessionId)
      void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      toast.success(res.message || '上下文压缩完成', { id: tid })
    } catch (e) {
      toast.error((e as Error).message, { id: tid })
    } finally {
      setCompacting(false)
    }
  }, [sessionId, running, compacting, qc])

  const handleRewind = useCallback(
    async (entryId: string, originalText: string) => {
      if (!sessionId) return
      await aiApi.rewind(sessionId, entryId)
      setInput(originalText)
      void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      toast.success('已回退到该消息节点，可修改后重新发送')
    },
    [sessionId, setInput, qc],
  )

  const handleFork = useCallback(
    async (entryId?: string | null) => {
      if (!sessionId) return
      try {
        const forked = await aiApi.fork(sessionId, entryId ?? activeLeafId ?? undefined)
        void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
        toast.success('已分叉为新会话')
        if (isDock) onSelectSession?.(forked.id)
        else navigate(`/agent/${forked.id}`)
      } catch (e) {
        toast.error((e as Error).message)
      }
    },
    [sessionId, activeLeafId, qc, isDock, onSelectSession, navigate],
  )

  const handleClone = useCallback(async () => {
    if (!sessionId) return
    try {
      const cloned = await aiApi.clone(sessionId)
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      toast.success('已克隆当前会话')
      if (isDock) onSelectSession?.(cloned.id)
      else navigate(`/agent/${cloned.id}`)
    } catch (e) {
      toast.error((e as Error).message)
    }
  }, [sessionId, qc, isDock, onSelectSession, navigate])

  const handleExport = useCallback(() => {
    if (!sessionId) return
    window.open(
      authBlobUrl(`/api/v1/ai/workspace/sessions/${encodeURIComponent(sessionId)}/export?format=html`),
      '_blank',
    )
  }, [sessionId])

  return {
    thinkingLevel,
    permissionMode,
    targetMachineCode,
    targetWorkDir,
    patchingTarget,
    compacting,
    effectiveModelId,
    effectiveModel,
    effectiveModelName,
    effectiveThinking,
    handlePatchConfig,
    handleCompact,
    handleRewind,
    handleFork,
    handleClone,
    handleExport,
  }
}
