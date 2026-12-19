import { describe, expect, it } from 'vitest';
import { parsePlanningProposal } from '../planningProposal';

describe('parsePlanningProposal — parent (KT-2302)', () => {
  it('keeps the parent of a create, of a create_many and of one of its tasks', () => {
    expect(parsePlanningProposal({ action: 'create', title: 'Sub', parent_id: 'KT-910' }))
      .toEqual({ action: 'create', title: 'Sub', parent_id: 'KT-910' });
    expect(parsePlanningProposal({
      action: 'create_many',
      parent_id: 'KT-910',
      tasks: [{ title: 'A' }, { title: 'B', parent_id: 'KT-911' }],
    })).toEqual({
      action: 'create_many',
      parent_id: 'KT-910',
      tasks: [{ title: 'A' }, { title: 'B', parent_id: 'KT-911' }],
    });
  });

  it('refuses a parent that is not a task reference, as the server does', () => {
    expect(parsePlanningProposal({ action: 'create', title: 'Sub', parent_id: '' })).toBeNull();
    expect(parsePlanningProposal({ action: 'create', title: 'Sub', parent_id: 910 })).toBeNull();
    expect(parsePlanningProposal({ action: 'create_many', parent_id: ' ', tasks: [{ title: 'A' }] })).toBeNull();
  });

  it('leaves a task without a parent at the top level', () => {
    expect(parsePlanningProposal({ action: 'create', title: 'Top' })).toEqual({ action: 'create', title: 'Top' });
  });

  // N4 — `null` names no parent, as the server reads it: the fence stands.
  it('reads a null parent as none', () => {
    expect(parsePlanningProposal({ action: 'create', title: 'Top', parent_id: null })).toEqual({ action: 'create', title: 'Top' });
    expect(parsePlanningProposal({ action: 'create_many', parent_id: null, tasks: [{ title: 'A', parent_id: null }] }))
      .toEqual({ action: 'create_many', tasks: [{ title: 'A' }] });
  });
});
