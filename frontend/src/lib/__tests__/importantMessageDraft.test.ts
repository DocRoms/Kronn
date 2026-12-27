import { afterEach, expect, it } from 'vitest';
import { discardImportantDraft, emptyDraft, readDraft, updateDraft } from '../importantMessageDraft';

const room = 'draft-optional-fields';

afterEach(() => discardImportantDraft(room));

it('keeps the submitted text on an uncertain retry and clears it on a fresh draft', () => {
  updateDraft(room, { submitted: 'first attempt', state: 'sending' });
  const firstId = readDraft(room).clientMessageId;
  updateDraft(room, { state: 'uncertain' });
  expect(readDraft(room)).toMatchObject({ submitted: 'first attempt', clientMessageId: firstId });

  updateDraft(room, emptyDraft());
  expect(readDraft(room)).toHaveProperty('submitted', undefined);
  expect(readDraft(room).clientMessageId).not.toBe(firstId);
});
