// KT-2325 — at 400 px the Agent step's « Outils » select (sized by its longest
// option) and a shadow's agent picker (sized by its model's name) spilled out of
// the step's column. Both are held to the column; their text is cut instead.

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { cssText, maxWidthBlock } from '../../test/cssBlocks';

const CSS = readFileSync(join(__dirname, '..', '..', 'pages', 'WorkflowsPage.css'), 'utf8');

/** The declarations of the first rule whose selector list is exactly `selector`. */
const ruleOf = (selector: string): string => {
  const match = CSS.match(new RegExp(`(?:^|\\})\\s*(?:/\\*[^*]*\\*+(?:[^/*][^*]*\\*+)*/\\s*)*${selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\s*\\{([^}]*)\\}`, 'm'));
  expect(match, `${selector} is styled`).not.toBeNull();
  return match![1];
};

describe('the Agent step fields at 400 px', () => {
  it('keeps a select within its column, its text cut', () => {
    const select = ruleOf('.wf-select');
    expect(select).toMatch(/max-width:\s*100%/);
    expect(select).toMatch(/text-overflow:\s*ellipsis/);
  });

  it('keeps a shadow agent picker within the shadow card', () => {
    expect(ruleOf('.wf-shadow-agent-fields')).toMatch(/max-width:\s*100%;[^}]*min-width:\s*0/);
    // The picker holds itself to its container (AgentSwitchPicker.css).
    const picker = readFileSync(join(__dirname, '..', '..', 'components', 'AgentSwitchPicker.css'), 'utf8');
    expect(picker).toMatch(/\.kr-agent-switch\s*\{[^}]*min-width:\s*0;[^}]*max-width:\s*100%/);
  });

  // The shadow editor's trigger cut « Personnalisé » to « Perso… » at 400 px.
  it('keeps the custom chip whole in a narrow agent picker, the name cut instead', () => {
    const picker = readFileSync(join(__dirname, '..', '..', 'components', 'AgentSwitchPicker.css'), 'utf8');
    expect(picker).toMatch(/\n\.kr-agent-switch-custom \{[^}]*\bflex: none;/);
    expect(picker).toMatch(/\n\.kr-agent-switch-name \{[^}]*min-width: 0;[^}]*text-overflow: ellipsis;/);
  });

  // At 400 px the model and effort pickers shared a row with the token field:
  // 67 and 73 px wide, « sonnet » and « Par défaut » could not be read.
  it('stacks the model, effort and token fields full width on a narrow screen, and only there', () => {
    const text = cssText(join(__dirname, '..', '..', 'pages', 'WorkflowsPage.css'));
    const narrow = maxWidthBlock(text, 640);
    expect(narrow).toMatch(/\.wf-agent-settings-fields,\s*\.wf-agent-settings-fields \.model-catalog-picker-fields\s*\{[^}]*flex-direction:\s*column;[^}]*align-items:\s*stretch;/);
    expect(text.replace(narrow, ''), 'a row at desktop width').not.toMatch(/\.wf-agent-settings-fields[^{]*\{[^}]*flex-direction:\s*column/);
  });

  // At 1440 px the effort picker, half of half the row, cut « Por defecto » to
  // « Por defect »: the two pickers take two thirds of the row, the tokens one.
  it('gives the model and effort pickers two thirds of the settings row', () => {
    expect(ruleOf('.wf-agent-settings-pickers')).toMatch(/flex:\s*2;/);
  });

  // The pickers' hint and reload button made their column taller, and the row
  // centred the token field 28 px below the « Modèle » label.
  it('lines the token field up with the pickers at desktop width', () => {
    expect(ruleOf('.wf-agent-settings-fields')).toMatch(/align-items:\s*flex-start;/);
  });
});
