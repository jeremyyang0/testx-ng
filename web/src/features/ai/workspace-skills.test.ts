import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { buildSlashCommands, filterSlashCommands, matchSlashTrigger } from './slash-menu-utils.ts'
import type { SkillRecord, WorkspaceSkillsSnapshot } from './types.ts'
import { formatWorkspaceSkillStatus, mergeActiveSkillsForSession } from './workspace-skills.ts'

function mkSkill(overrides: Partial<SkillRecord> & Pick<SkillRecord, 'id' | 'slug' | 'name'>): SkillRecord {
  return {
    description: '',
    content: '',
    files: {},
    is_builtin: false,
    is_enabled: true,
    scope: 'global',
    created_at: '2026-12-29T00:00:00Z',
    updated_at: '2026-12-29T00:00:00Z',
    ...overrides,
  }
}

describe('mergeActiveSkillsForSession', () => {
  it('places enabled workspace skills first and overrides same-slug platform/user skills', () => {
    const globalSkills = [
      mkSkill({ id: 'g-1', slug: 'deploy-check', name: '平台部署检查', scope: 'global', is_builtin: true }),
      mkSkill({ id: 'g-2', slug: 'case-live-debugging', name: '断点排障', scope: 'global', is_builtin: true }),
    ]
    const userSkills = [
      mkSkill({ id: 'u-1', slug: 'my-note', name: '个人笔记', scope: 'user' }),
    ]
    const wsSnapshot: WorkspaceSkillsSnapshot = {
      machine_code: 'WIN-01',
      work_dir: 'D:\\repo',
      scanned: true,
      disabled_skill_ids: ['ws:skills:disabled-one'],
      skills: [
        mkSkill({
          id: 'ws:skills:deploy-check',
          slug: 'deploy-check',
          name: '项目目录部署检查',
          scope: 'workspace',
          workspace: {
            machine_code: 'WIN-01',
            work_dir: 'D:\\repo',
            source_root: 'skills',
            relative_dir: 'skills/deploy-check',
            remote_dir: 'D:\\repo\\skills\\deploy-check',
            remote_skill_md: 'D:\\repo\\skills\\deploy-check\\SKILL.md',
          },
        }),
        mkSkill({
          id: 'ws:skills:disabled-one',
          slug: 'disabled-one',
          name: '已停用目录技能',
          scope: 'workspace',
        }),
      ],
    }

    const res = mergeActiveSkillsForSession(
      { global: globalSkills, user: userSkills },
      ['u-1'],
      wsSnapshot,
    )

    assert.equal(res.workspaceTotalCount, 2)
    assert.equal(res.workspaceEnabledCount, 1)
    assert.deepEqual(res.overriddenSlugs, ['deploy-check'])
    assert.deepEqual(
      res.activeSkills.map((s) => `${s.scope}:${s.slug}`),
      ['workspace:deploy-check', 'global:case-live-debugging'],
    )
  })
})

describe('buildSlashCommands & filterSlashCommands', () => {
  it('orders workspace skills first with 目录 badge and matches by slug or keyword', () => {
    const skills = [
      mkSkill({ id: 'g-1', slug: 'testx-business-workflow', name: '业务导航', scope: 'global', is_builtin: true }),
      mkSkill({
        id: 'ws-1',
        slug: 'local-runner',
        name: '本地脚本助手',
        description: '运行工作目录脚本',
        scope: 'workspace',
        workspace: {
          machine_code: 'WIN-01',
          work_dir: 'D:\\repo',
          source_root: '.agents/skills',
          relative_dir: '.agents/skills/local-runner',
          remote_dir: 'D:\\repo\\.agents\\skills\\local-runner',
          remote_skill_md: 'D:\\repo\\.agents\\skills\\local-runner\\SKILL.md',
        },
      }),
    ]

    const cmds = buildSlashCommands(skills, { hasSessionId: true })
    assert.equal(cmds[0].command, '/local-runner')
    assert.equal(cmds[0].badge, '目录')
    assert.equal(cmds[0].skillScope, 'workspace')
    assert.equal(cmds[1].command, '/testx-business-workflow')
    assert.equal(cmds[1].badge, '内置')

    const trigger = matchSlashTrigger('/loc', 4)
    assert.deepEqual(trigger, { start: 0, end: 4, keyword: 'loc' })

    const filtered = filterSlashCommands(cmds, '/loc', 4)
    assert.equal(filtered.length, 1)
    assert.equal(filtered[0].command, '/local-runner')

    const byDirKeyword = filterSlashCommands(cmds, '/目录', 3)
    assert.equal(byDirKeyword.length, 1)
    assert.equal(byDirKeyword[0].command, '/local-runner')
  })
})

describe('formatWorkspaceSkillStatus', () => {
  it('renders hidden, loading, error, empty, and loaded states accurately', () => {
    assert.equal(formatWorkspaceSkillStatus(null, false, false).visible, false)

    const loading = formatWorkspaceSkillStatus(null, false, true)
    assert.equal(loading.visible, true)
    assert.equal(loading.tone, 'loading')

    const err = formatWorkspaceSkillStatus(
      { skills: [], disabled_skill_ids: [], scanned: true, error: '机器离线' },
      false,
      true,
    )
    assert.equal(err.tone, 'error')
    assert.equal(err.title, '机器离线')

    const empty = formatWorkspaceSkillStatus(
      { skills: [], disabled_skill_ids: [], scanned: true },
      false,
      true,
    )
    assert.equal(empty.tone, 'empty')
    assert.equal(empty.label, '未发现目录技能')

    const partial = formatWorkspaceSkillStatus(
      {
        skills: [
          mkSkill({ id: 'ws-1', slug: 'a', name: 'A', scope: 'workspace' }),
          mkSkill({ id: 'ws-2', slug: 'b', name: 'B', scope: 'workspace' }),
        ],
        disabled_skill_ids: ['ws-2'],
        scanned: true,
      },
      false,
      true,
    )
    assert.equal(partial.tone, 'ready')
    assert.equal(partial.label, '目录技能 1/2 已启用')
  })
})
