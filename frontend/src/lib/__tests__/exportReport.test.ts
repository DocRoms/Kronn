import { describe, expect, it } from 'vitest';
import { citationCounts, citedIn, placeLabel } from '../exportReport';

const item = {
  kind: 'workflow', id: '0ceb120c-0000-4000-8000-000000000001', name: 'autoCode — lecture Jira',
  project: 'demo_web', included: true, missing: false,
  named_in: [
    { workflow_id: 'wf-1', owner: 'Suivi', step: 'cycle' },
    { workflow_id: 'wf-1', owner: 'Suivi', step: 'retry' },
    { workflow_id: 'wf-2', owner: 'Jira', step: 'read' },
    { owner: 'Daily' },
  ],
};

describe('citedIn (KT-2206)', () => {
  it('reads the list of a workflow file and of an Artifact bundle', () => {
    expect(citedIn(JSON.stringify({ version: 1, cited: [item] }))).toEqual([item]);
    expect(citedIn({ cited: [item] })).toEqual([item]);
  });

  it('drops malformed entries', () => {
    const content = JSON.stringify({ cited: [item, null, 'x', { ...item, id: 3 }, { ...item, named_in: [{ step: 'a' }] }, { ...item, missing: 'no' }] });
    expect(citedIn(content)).toEqual([item]);
  });

  it('is empty for a file without the list, with another shape, or that is no JSON', () => {
    expect(citedIn('{"version":1}')).toEqual([]);
    expect(citedIn('{"cited":{"kind":"workflow"}}')).toEqual([]);
    expect(citedIn('null')).toEqual([]);
    expect(citedIn('not json')).toEqual([]);
    expect(citedIn(undefined)).toEqual([]);
  });
});

describe('citationCounts', () => {
  it('counts the citing steps and their workflows, not the owners that name it themselves', () => {
    expect(citationCounts(item)).toEqual({ steps: 3, workflows: 2 });
  });
});

describe('placeLabel', () => {
  it('writes the workflow then the step, or the owner alone', () => {
    expect(placeLabel(item.named_in[0])).toBe('Suivi › cycle');
    expect(placeLabel(item.named_in[3])).toBe('Daily');
  });
});
