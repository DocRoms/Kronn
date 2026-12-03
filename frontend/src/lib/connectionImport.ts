/**
 * KT-2203 — what the importer chose for each connection the file names that
 * this Kronn lacks, and the choices the import request carries.
 */
import { AGENT_LABELS } from './constants';
import type { AgentType, ConnectionImportChoice, ConnectionImportNeed, ConnectionImportNote } from '../types/generated';

/** The importer's pick per need (`kind:id`): a local id, or `null` for later. */
export type ConnectionPicks = Record<string, string | null>;

export const connectionKey = (need: ConnectionImportNeed) => `${need.kind}:${need.id}`;

/** What a need is bound to now: the user's pick, else the preselected one. */
export function connectionTarget(need: ConnectionImportNeed, picks: ConnectionPicks): string | null {
  const key = connectionKey(need);
  const picked = key in picks ? picks[key] : need.preselected;
  return picked && need.candidates.some(candidate => candidate.id === picked) ? picked : null;
}

/** One explicit choice per need, so a row left « later » keeps the file's id. */
export function connectionChoices(needs: ConnectionImportNeed[], picks: ConnectionPicks): ConnectionImportChoice[] {
  return needs.map(need => ({ kind: need.kind, source_id: need.id, target_id: connectionTarget(need, picks) }));
}

/** Whether a row is still to configure later. */
export function connectionsPending(needs: ConnectionImportNeed[], picks: ConnectionPicks): boolean {
  return needs.some(need => !connectionTarget(need, picks));
}

type Translate = (key: string, ...args: (string | number)[]) => string;

export const agentName = (agent: AgentType) => AGENT_LABELS[agent] ?? agent;

/** What a model connection must serve where the file uses it, in words
 *  (« pour LiteLLM / modèle de décision m »); empty when nothing narrows it. */
export function connectionRequirement(need: ConnectionImportNeed, t: Translate): string {
  return [
    ...(need.for_agents ?? []).map(agent => t('imp.connections.forAgent', agentName(agent))),
    ...(need.for_decision_models ?? []).map(model => t('imp.connections.forDecision', model)),
  ].join(' / ');
}

/** What a Quick Prompt left without its connection runs on, one sentence per
 *  prompt: its agent's default endpoint here, or nothing for a Custom one. */
export function promptWithoutConnection(owner: string, agent: AgentType, t: Translate): string {
  return agent === 'Custom'
    ? t('imp.connections.promptCustom', owner)
    : t('imp.connections.promptDefault', owner, agentName(agent));
}

/** Where a note's connection is used, in words: the workflow and its step
 *  (and shadow, merge or decision), its trigger, or the Quick object. */
function notePlace(note: ConnectionImportNote, t: Translate): string {
  if (note.owner_kind === 'quick_api') return t('imp.connections.note.quick_api', note.owner);
  if (note.owner_kind === 'quick_prompt') return t('imp.connections.usedBy.quick_prompt', note.owner);
  if (note.part === 'trigger') return t('imp.connections.trigger', note.owner);
  if (!note.step) return t('imp.connections.note.workflow', note.owner);
  const step = t('imp.connections.note.step', note.owner, note.step);
  if (note.part === 'shadow') return t('imp.connections.note.shadow', step, note.shadow_id ?? '');
  if (note.part === 'merge') return t('imp.connections.note.merge', step);
  if (note.part === 'decision') return t('imp.connections.note.decision', step);
  return step;
}

/** What the server says an import left to configure about one connection,
 *  in the UI's language (`message` is its English form). */
export function connectionNoteText(note: ConnectionImportNote, t: Translate): string {
  const agent = (value: AgentType | null) => (value ? agentName(value) : '');
  switch (note.reason) {
    case 'prompt_custom':
    case 'prompt_default_endpoint':
      return promptWithoutConnection(note.owner, note.agent ?? 'Custom', t);
    case 'other_agent':
      return t('imp.connections.note.otherAgent', notePlace(note, t), note.connection_label ?? note.connection_id,
        agent(note.expected_agent), agent(note.agent));
    case 'decision_model':
      // A step on a connection calls its own model: without one, none serves it.
      return note.decision_model
        ? t('imp.connections.note.decisionModel', notePlace(note, t), note.connection_label ?? note.connection_id,
          note.decision_model)
        : t('imp.connections.note.decisionNoModel', notePlace(note, t), note.connection_label ?? note.connection_id);
    case 'missing':
      if (note.kind === 'model_connection') return t('imp.connections.note.missingModel', notePlace(note, t), note.connection_id);
      return note.plugin_name
        ? t('imp.connections.note.missingPlugin', notePlace(note, t), note.plugin_name, note.connection_id)
        : t('imp.connections.note.missingPluginUnknown', notePlace(note, t), note.connection_id);
    default:
      return note.message;
  }
}
