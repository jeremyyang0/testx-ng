import type { SkillRecord, WorkspaceSkillsSnapshot } from './types'

export interface MergedSessionSkills {
  activeSkills: SkillRecord[]
  workspaceEnabledCount: number
  workspaceTotalCount: number
  overriddenSlugs: string[]
}

/**
 * 合并当前会话有效技能：
 * - 目录技能（scope === "workspace"）优先置顶；
 * - 若目录技能与平台全局/个人技能存在同名 slug（不区分大小写），在当前会话内由目录技能覆盖；
 * - 平台/个人技能遵循全局 disabledSkillIds，目录技能遵循当前会话临时 disabled_skill_ids。
 */
export function mergeActiveSkillsForSession(
  skills: { global: SkillRecord[]; user: SkillRecord[] },
  disabledPlatformSkillIds: string[] = [],
  workspaceSnapshot?: WorkspaceSkillsSnapshot | null,
): MergedSessionSkills {
  const disabledPlatform = new Set(disabledPlatformSkillIds || [])
  const wsSkills = workspaceSnapshot?.skills || []
  const disabledWs = new Set(workspaceSnapshot?.disabled_skill_ids || [])

  const enabledWs: SkillRecord[] = []
  const seenSlugs = new Set<string>()
  for (const s of wsSkills) {
    if (!s.is_enabled || disabledWs.has(s.id)) continue
    const key = s.slug.trim().toLowerCase()
    if (!key || seenSlugs.has(key)) continue
    seenSlugs.add(key)
    enabledWs.push(s)
  }

  const overriddenSlugs: string[] = []
  const platformActive: SkillRecord[] = []
  for (const s of [...skills.global, ...skills.user]) {
    if (!s.is_enabled || disabledPlatform.has(s.id)) continue
    const key = s.slug.trim().toLowerCase()
    if (seenSlugs.has(key)) {
      if (!overriddenSlugs.includes(s.slug)) overriddenSlugs.push(s.slug)
      continue
    }
    platformActive.push(s)
  }

  return {
    activeSkills: [...enabledWs, ...platformActive],
    workspaceEnabledCount: enabledWs.length,
    workspaceTotalCount: wsSkills.length,
    overriddenSlugs,
  }
}

export interface WorkspaceSkillStatusSummary {
  visible: boolean
  tone: 'loading' | 'error' | 'ready' | 'empty'
  label: string
  title: string
}

export function formatWorkspaceSkillStatus(
  snapshot: WorkspaceSkillsSnapshot | null | undefined,
  refreshing: boolean,
  hasTargetWorkDir: boolean,
): WorkspaceSkillStatusSummary {
  if (!hasTargetWorkDir) {
    return { visible: false, tone: 'empty', label: '', title: '' }
  }
  if (refreshing || !snapshot?.scanned) {
    return {
      visible: true,
      tone: 'loading',
      label: '扫描目录技能…',
      title: '正在扫描所选工作目录下的 skills',
    }
  }
  if (snapshot.error) {
    return {
      visible: true,
      tone: 'error',
      label: '目录技能加载失败',
      title: snapshot.error,
    }
  }
  const total = snapshot.skills.length
  const disabledSet = new Set(snapshot.disabled_skill_ids || [])
  const enabled = snapshot.skills.filter((s) => s.is_enabled && !disabledSet.has(s.id)).length
  if (total === 0) {
    return {
      visible: true,
      tone: 'empty',
      label: '未发现目录技能',
      title: '工作目录下未检测到 .agents/skills、.claude/skills、.codex/skills 或 skills 中的 SKILL.md',
    }
  }
  const label =
    enabled === total
      ? `已加载 ${total} 个目录技能`
      : `目录技能 ${enabled}/${total} 已启用`
  const names = snapshot.skills.map((s) => `/${s.slug}`).join('、')
  return {
    visible: true,
    tone: 'ready',
    label,
    title: `点击查看当前工作目录临时注册的技能：${names}`,
  }
}
