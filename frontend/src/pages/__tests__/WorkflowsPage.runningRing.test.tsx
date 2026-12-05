// Which automation is running, told on its row.
//
// Kronn already knew: the activity bell panel lists the active runs. But it is a
// popover you have to open, so the sidebar answered "something is running" and
// never "which one" — which is the question actually being asked. Since KT-1893
// the row says it as its status, « En cours » with a spinner beside the icon
// (the inventory of WorkflowsPage.test.tsx renders it).

import { describe, expect, it } from 'vitest';
import { isWorkflowRunning } from '../../lib/runFilters';

describe('the running state of an automation row', () => {
  it('counts a claimed run as running, not only a streaming one', () => {
    // A run that is Pending is already the answer to "which one is going?".
    // Excluding it would leave the card blank for exactly the seconds the
    // operator is looking at it.
    expect(isWorkflowRunning('Running')).toBe(true);
    expect(isWorkflowRunning('Pending')).toBe(true);

    expect(isWorkflowRunning('Success')).toBe(false);
    expect(isWorkflowRunning('Failed')).toBe(false);
    expect(isWorkflowRunning('Cancelled')).toBe(false);
    // A workflow that never ran has no last run at all.
    expect(isWorkflowRunning(null)).toBe(false);
    expect(isWorkflowRunning(undefined)).toBe(false);
  });
});
