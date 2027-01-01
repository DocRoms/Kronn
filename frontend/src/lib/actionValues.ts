import type { DiscussionAction, DiscussionActionValue, LivePageAction } from '../types/generated';

/** A `project_env`/`kronn_context` value is only ever editable when its own
 * declaration opted into an audited manual override; it then stays optional
 * — Kronn still resolves it when the launcher leaves the field blank. */
export function isEditableValue(value: DiscussionActionValue): boolean {
  // KT-2307: what the button does not ask for is told, never typed.
  return !value.unlisted && (value.provenance === 'user_input' || value.provenance === 'agent_suggestion'
    || value.allow_manual_override);
}

/** What the fields of a launch card hold before the person types. */
export function initialValues(action: DiscussionAction | LivePageAction, prefill?: Record<string, string>): Record<string, string> {
  return Object.fromEntries(action.values
    .filter(isEditableValue)
    .map(value => [value.name, prefill?.[value.name] ?? value.value ?? value.suggested_value ?? '']));
}
