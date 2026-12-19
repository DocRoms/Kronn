import { ChevronDown, ChevronRight } from 'lucide-react';
import type { ReactNode } from 'react';
import './ActivityToggle.css';

/** The same disclosure for the running agent and its saved activity. */
export function ActivityToggle({ open, onToggle, controls, testId, nested, children }: {
  open: boolean;
  onToggle: () => void;
  controls: string;
  testId?: string;
  nested?: boolean;
  children: ReactNode;
}) {
  const Icon = open ? ChevronDown : ChevronRight;
  return (
    <button type="button" className={nested ? 'disc-logs-toggle' : 'agent-working-details-toggle'} aria-expanded={open} aria-controls={controls}
      onClick={onToggle} data-testid={testId}>
      <Icon size={12} aria-hidden="true" />
      {children}
    </button>
  );
}
