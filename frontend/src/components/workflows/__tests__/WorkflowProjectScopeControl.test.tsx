import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string) => key, locale: 'en', setLocale: () => {} }),
}));

import { WorkflowProjectScopeControl } from '../WorkflowProjectScopeControl';

const projects = [
  { id: 'home', name: 'Front Site' },
  { id: 'node', name: 'Front Node' },
  { id: 'api', name: 'API' },
];

describe('WorkflowProjectScopeControl (KT-851)', () => {
  it('switches between this project only, all projects and chosen projects', () => {
    const onChange = vi.fn();
    render(<WorkflowProjectScopeControl value={null} onChange={onChange} projects={projects} homeProjectId="home" />);
    expect(screen.getByLabelText('wiz.projectScope.home')).toBeChecked();
    fireEvent.click(screen.getByLabelText('wiz.projectScope.all'));
    expect(onChange).toHaveBeenLastCalledWith({ type: 'All' });
    fireEvent.click(screen.getByLabelText('wiz.projectScope.chosen'));
    expect(onChange).toHaveBeenLastCalledWith({ type: 'Projects', project_ids: [] });
    expect(screen.getByText('wiz.projectScope.hint')).toBeInTheDocument();
  });

  it('lists the other projects, the home one being always served', () => {
    const onChange = vi.fn();
    render(
      <WorkflowProjectScopeControl
        value={{ type: 'Projects', project_ids: ['api'] }}
        onChange={onChange}
        projects={projects}
        homeProjectId="home"
      />,
    );
    expect(screen.queryByLabelText('Front Site')).not.toBeInTheDocument();
    expect(screen.getByLabelText('API')).toBeChecked();
    fireEvent.click(screen.getByLabelText('Front Node'));
    expect(onChange).toHaveBeenLastCalledWith({ type: 'Projects', project_ids: ['api', 'node'] });
    fireEvent.click(screen.getByLabelText('API'));
    expect(onChange).toHaveBeenLastCalledWith({ type: 'Projects', project_ids: [] });
    fireEvent.click(screen.getByLabelText('wiz.projectScope.home'));
    expect(onChange).toHaveBeenLastCalledWith(null);
  });

  it('names the default « no project » while the workflow has none (KT-2325)', () => {
    const onChange = vi.fn();
    const { rerender } = render(<WorkflowProjectScopeControl value={null} onChange={onChange} projects={projects} homeProjectId="" />);
    expect(screen.getByLabelText('wiz.projectScope.noProject')).toBeChecked();
    expect(screen.queryByLabelText('wiz.projectScope.home')).toBeNull();
    fireEvent.click(screen.getByLabelText('wiz.projectScope.all'));
    expect(onChange).toHaveBeenLastCalledWith({ type: 'All' });
    // A chosen project brings « this project only » back.
    rerender(<WorkflowProjectScopeControl value={null} onChange={onChange} projects={projects} homeProjectId="home" />);
    expect(screen.getByLabelText('wiz.projectScope.home')).toBeChecked();
    expect(screen.queryByLabelText('wiz.projectScope.noProject')).toBeNull();
  });

  it('explains a global workflow asks for its project', () => {
    render(<WorkflowProjectScopeControl value={{ type: 'All' }} onChange={() => {}} projects={projects} homeProjectId="" />);
    expect(screen.getByLabelText('wiz.projectScope.all')).toBeChecked();
    expect(screen.getByText('wiz.projectScope.hintGlobal')).toBeInTheDocument();
  });

  it('renders one option per line with the wizard classes only (KT-1709)', () => {
    render(
      <WorkflowProjectScopeControl
        value={{ type: 'Projects', project_ids: [] }}
        onChange={() => {}}
        projects={projects}
        homeProjectId="home"
      />,
    );
    const root = screen.getByTestId('workflow-project-scope');
    expect(root).toHaveClass('wf-scope');
    const options = root.querySelector('.wf-scope-options') as HTMLElement;
    const radios = Array.from(options.querySelectorAll('label'));
    expect(radios).toHaveLength(3);
    radios.forEach(label => expect(label).toHaveClass('wf-checkbox-label'));
    const checkboxes = Array.from(root.querySelectorAll('.wf-scope-projects label'));
    expect(checkboxes).toHaveLength(2);
    checkboxes.forEach(label => expect(label).toHaveClass('wf-checkbox-label'));
    expect(screen.getByText('wiz.projectScope.hint')).toHaveClass('wf-field-hint');
    // No utility class the wizard stylesheet does not define.
    const unstyled = ['flex', 'items-center', 'ml-6', 'text-sm', 'text-2xs'];
    root.querySelectorAll('*').forEach(node => {
      unstyled.forEach(cls => expect(node).not.toHaveClass(cls));
    });
  });
});
