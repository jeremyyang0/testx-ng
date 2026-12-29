import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  COMPOSER_MAX_HEIGHT_DOCK_PX,
  COMPOSER_MAX_HEIGHT_FULL_PX,
  COMPOSER_MIN_HEIGHT_PX,
  computeComposerTextareaLayout,
} from './composer-layout.ts'

describe('ai/composer-layout', () => {
  it('enforces comfortable minHeight when content is empty or single-line', () => {
    assert.deepEqual(
      computeComposerTextareaLayout(28, COMPOSER_MIN_HEIGHT_PX, COMPOSER_MAX_HEIGHT_DOCK_PX),
      { height: COMPOSER_MIN_HEIGHT_PX, overflowY: 'hidden' },
    )
  })

  it('grows with content height without showing scrollbar until maxHeight is exceeded', () => {
    assert.deepEqual(
      computeComposerTextareaLayout(124.2, COMPOSER_MIN_HEIGHT_PX, COMPOSER_MAX_HEIGHT_FULL_PX),
      { height: 125, overflowY: 'hidden' },
    )
    assert.deepEqual(
      computeComposerTextareaLayout(COMPOSER_MAX_HEIGHT_FULL_PX, COMPOSER_MIN_HEIGHT_PX, COMPOSER_MAX_HEIGHT_FULL_PX),
      { height: COMPOSER_MAX_HEIGHT_FULL_PX, overflowY: 'hidden' },
    )
  })

  it('clamps height at maxHeight and enables internal scrolling once overflowed', () => {
    assert.deepEqual(
      computeComposerTextareaLayout(420, COMPOSER_MIN_HEIGHT_PX, COMPOSER_MAX_HEIGHT_DOCK_PX),
      { height: COMPOSER_MAX_HEIGHT_DOCK_PX, overflowY: 'auto' },
    )
    assert.deepEqual(
      computeComposerTextareaLayout(420, COMPOSER_MIN_HEIGHT_PX, COMPOSER_MAX_HEIGHT_FULL_PX),
      { height: COMPOSER_MAX_HEIGHT_FULL_PX, overflowY: 'auto' },
    )
  })
})
