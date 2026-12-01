import { describe, expect, it } from 'vitest';
import { isFinishedRunStatus, pageWantsRuns } from '../live-page-runs';

describe('pageWantsRuns', () => {
  it.each([
    ['<meta name="kronn-runs">', true],
    ["<meta charset=utf-8><META NAME='kronn-runs' content=project>", true],
    ['<meta name=kronn-runs>', true],
    ['<meta name="kronn-runs-extra">', false],
    ['<p>kronn-runs</p>', false],
    ['<meta name="description" content="kronn-runs">', false],
  ])('%s → %s', (html, expected) => {
    expect(pageWantsRuns(html)).toBe(expected);
  });
});

describe('isFinishedRunStatus', () => {
  it('keeps a Gate and a quota wait in the list', () => {
    expect(isFinishedRunStatus('WaitingApproval')).toBe(false);
    expect(isFinishedRunStatus('WaitingQuota')).toBe(false);
    expect(isFinishedRunStatus('Failed')).toBe(true);
  });
});
