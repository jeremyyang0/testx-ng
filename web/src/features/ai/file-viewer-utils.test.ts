import assert from 'node:assert/strict'
import test from 'node:test'
import {
  basenameFromPath,
  classifyPreviewKind,
  joinRemotePath,
  makeAttachmentFileTarget,
  makeCodeKbFileTarget,
  makeRemoteFileTarget,
  parseCodeEvidenceRef,
  parseDelimitedTable,
  parseMachineFileHref,
  resolveHighlightLanguage,
  splitPathBreadcrumbs,
} from './file-viewer-utils.ts'
import { splitHighlightedHtmlByLine } from './components/code-highlight.ts'

test('parseMachineFileHref parses Windows, POSIX, encoded, and line-anchored links', () => {
  assert.deepEqual(
    parseMachineFileHref('machine://WIN-01/D:/work/testx/presets.rs#L292-L315'),
    {
      machineCode: 'WIN-01',
      path: 'D:/work/testx/presets.rs',
      filename: 'presets.rs',
      lineStart: 292,
      lineEnd: 315,
    },
  )

  assert.deepEqual(
    parseMachineFileHref('machine://WIN-01/F:/Code/my%20app/report.html#L42'),
    {
      machineCode: 'WIN-01',
      path: 'F:/Code/my app/report.html',
      filename: 'report.html',
      lineStart: 42,
      lineEnd: 42,
    },
  )

  // Linux explicit double-slash absolute path
  assert.deepEqual(
    parseMachineFileHref('machine://LNX-02//srv/pzagent/logs/run.log#L10-25'),
    {
      machineCode: 'LNX-02',
      path: '/srv/pzagent/logs/run.log',
      filename: 'run.log',
      lineStart: 10,
      lineEnd: 25,
    },
  )

  // Linux well-known top-level root with single slash
  assert.deepEqual(
    parseMachineFileHref('machine://LNX-02/home/tester/summary.md'),
    {
      machineCode: 'LNX-02',
      path: '/home/tester/summary.md',
      filename: 'summary.md',
      lineStart: undefined,
      lineEnd: undefined,
    },
  )

  // Relative path resolved against session targetWorkDir
  assert.deepEqual(
    parseMachineFileHref('machine://WIN-01/src/main.rs', 'D:\\workspace\\demo'),
    {
      machineCode: 'WIN-01',
      path: 'D:\\workspace\\demo\\src/main.rs',
      filename: 'main.rs',
      lineStart: undefined,
      lineEnd: undefined,
    },
  )

  // Relative path without targetWorkDir stays relative for remote workspace resolution
  assert.deepEqual(parseMachineFileHref('machine://WIN-01/scripts/run.py'), {
    machineCode: 'WIN-01',
    path: 'scripts/run.py',
    filename: 'run.py',
    lineStart: undefined,
    lineEnd: undefined,
  })

  // Invalid / non-machine URLs rejected cleanly
  assert.equal(parseMachineFileHref('https://example.com/a.html'), null)
  assert.equal(parseMachineFileHref('machine://'), null)
  assert.equal(parseMachineFileHref('machine://WIN-01'), null)
  assert.equal(parseMachineFileHref('machine://WIN-01/'), null)
})

test('splitPathBreadcrumbs formats remote and attachment breadcrumbs cleanly', () => {
  assert.deepEqual(
    splitPathBreadcrumbs({
      source: 'remote',
      machineCode: 'WIN-01',
      path: 'D:\\work\\testx\\presets.rs',
      filename: 'presets.rs',
    }),
    ['WIN-01', 'D:', 'work', 'testx', 'presets.rs'],
  )

  assert.deepEqual(
    splitPathBreadcrumbs({
      source: 'remote',
      machineCode: 'LNX-01',
      path: '/srv/app/report.html',
      filename: 'report.html',
    }),
    ['LNX-01', 'srv', 'app', 'report.html'],
  )

  assert.deepEqual(
    splitPathBreadcrumbs({
      source: 'attachment',
      path: 'report.html',
      filename: 'report.html',
    }),
    ['平台文件', 'report.html'],
  )
})

test('classifyPreviewKind and resolveHighlightLanguage cover all supported formats', () => {
  assert.equal(classifyPreviewKind('report.html'), 'html')
  assert.equal(classifyPreviewKind('index.HTM'), 'html')
  assert.equal(classifyPreviewKind('README.md'), 'markdown')
  assert.equal(classifyPreviewKind('fix.patch'), 'diff')
  assert.equal(classifyPreviewKind('arch.svg'), 'image')
  assert.equal(classifyPreviewKind('shot.png'), 'image')
  assert.equal(classifyPreviewKind('demo.mp4'), 'media')
  assert.equal(classifyPreviewKind('voice.mp3'), 'media')
  assert.equal(classifyPreviewKind('spec.pdf'), 'pdf')
  assert.equal(classifyPreviewKind('plan.docx'), 'docx')
  assert.equal(classifyPreviewKind('deck.pptx'), 'pptx')
  assert.equal(classifyPreviewKind('metrics.csv'), 'spreadsheet')
  assert.equal(classifyPreviewKind('sheet.xlsx'), 'spreadsheet')
  assert.equal(classifyPreviewKind('presets.rs'), 'code')
  assert.equal(classifyPreviewKind('Dockerfile'), 'code')
  assert.equal(classifyPreviewKind('output.log'), 'text')
  assert.equal(classifyPreviewKind('noext', 'text/html; charset=utf-8'), 'html')

  assert.equal(resolveHighlightLanguage('presets.rs'), 'rust')
  assert.equal(resolveHighlightLanguage('test_login.py'), 'python')
  assert.equal(resolveHighlightLanguage('report.html'), 'xml')
  assert.equal(resolveHighlightLanguage('Cargo.toml'), 'ini')
  assert.equal(resolveHighlightLanguage('Dockerfile.prod'), 'dockerfile')
  assert.equal(resolveHighlightLanguage('plain.log'), null)
})

test('joinRemotePath and target builders construct stable IDs', () => {
  assert.equal(joinRemotePath('D:\\work', 'sub/a.py'), 'D:\\work\\sub/a.py')
  assert.equal(joinRemotePath('/srv/app/', 'logs/err.log'), '/srv/app/logs/err.log')
  assert.equal(joinRemotePath('/srv/app', '/etc/hosts'), '/etc/hosts')
  assert.equal(basenameFromPath('D:\\work\\foo\\bar.rs'), 'bar.rs')

  const remote = makeRemoteFileTarget({
    machineCode: 'WIN-01',
    path: 'D:\\work\\a.py',
    lineStart: 12,
  })
  assert.equal(remote.id, 'remote:WIN-01:D:/work/a.py')
  assert.equal(remote.filename, 'a.py')
  assert.equal(remote.lineStart, 12)
  assert.equal(remote.lineEnd, 12)

  const att = makeAttachmentFileTarget(
    { attachment_id: 'att-1', filename: 'report.html', size_bytes: 512 },
    { publicMode: true },
  )
  assert.equal(att.id, 'attachment:att-1')
  assert.equal(att.contentUrl, '/api/v1/ai/workspace/attachments/att-1/content')
  assert.equal(att.downloadUrl, '/api/v1/ai/workspace/attachments/att-1/content?download=1')
  assert.equal(att.publicMode, true)
})

test('parseDelimitedTable handles UTF-8 BOM, quoted commas, escaped quotes, and truncation', () => {
  const csv = '\uFEFFcase,status,detail\r\n"login, v2",failed,"expected ""ok"", got 500"\r\nlogout,passed,ok\r\n'
  const parsed = parseDelimitedTable(csv, ',', 10)
  assert.deepEqual(parsed.headers, ['case', 'status', 'detail'])
  assert.deepEqual(parsed.rows, [
    ['login, v2', 'failed', 'expected "ok", got 500'],
    ['logout', 'passed', 'ok'],
  ])
  assert.equal(parsed.truncated, false)

  const exact = parseDelimitedTable('a\n1\n2\n', ',', 2)
  assert.equal(exact.truncated, false)
  assert.deepEqual(exact.headers, ['a'])
  assert.deepEqual(exact.rows, [['1'], ['2']])

  const capped = parseDelimitedTable('a\n1\n2\n3\n', ',', 2)
  assert.equal(capped.truncated, true)
  assert.deepEqual(capped.headers, ['a'])
  assert.deepEqual(capped.rows, [['1'], ['2']])
})

test('splitHighlightedHtmlByLine rebalances multiline span tags across line breaks', () => {
  const html = '<span class="hljs-comment">/* line 1\nline 2\nline 3 */</span>\n<span class="hljs-keyword">fn</span> main()'
  const lines = splitHighlightedHtmlByLine(html)
  assert.deepEqual(lines, [
    '<span class="hljs-comment">/* line 1</span>',
    '<span class="hljs-comment">line 2</span>',
    '<span class="hljs-comment">line 3 */</span>',
    '<span class="hljs-keyword">fn</span> main()',
  ])
})

test('parseCodeEvidenceRef and makeCodeKbFileTarget build code KB targets and breadcrumbs', () => {
  assert.deepEqual(
    parseCodeEvidenceRef('code:kb-123:src/mesh/MeshDialog.cpp#L10-L42'),
    {
      kbId: 'kb-123',
      path: 'src/mesh/MeshDialog.cpp',
      lineStart: 10,
      lineEnd: 42,
    },
  )
  assert.equal(parseCodeEvidenceRef('kb:doc-1:3'), null)

  const target = makeCodeKbFileTarget({
    kbId: 'kb-123',
    kbName: '主工程代码库',
    path: '/src/mesh/MeshDialog.cpp',
    lineStart: 10,
    lineEnd: 42,
  })
  assert.equal(target.id, 'code_kb:kb-123:src/mesh/MeshDialog.cpp')
  assert.equal(target.source, 'code_kb')
  assert.equal(target.filename, 'MeshDialog.cpp')
  assert.deepEqual(splitPathBreadcrumbs(target), [
    '主工程代码库',
    'src',
    'mesh',
    'MeshDialog.cpp',
  ])
})
