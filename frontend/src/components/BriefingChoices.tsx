import type { KeyboardEvent } from 'react';

interface BriefingChoicesProps<Id extends string> {
  /** The question, read before the choices. */
  label: string;
  options: readonly { id: Id; label: string }[];
  value: Id;
  onChoose: (id: Id) => void;
}

const STEP: Partial<Record<string, number>> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };

/** One choice among a few, as buttons. Tab reaches the chosen one and the
 *  arrows move to the others, as in any radio group. */
export function BriefingChoices<Id extends string>({ label, options, value, onChoose }: BriefingChoicesProps<Id>) {
  const chosen = options.findIndex(option => option.id === value);
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = STEP[event.key];
    if (step === undefined) return;
    event.preventDefault();
    const radios = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    const from = radios.findIndex(radio => radio === document.activeElement);
    const next = radios[(from + step + radios.length) % radios.length];
    next?.focus();
    // The same path as a click, which the form watches to know it was edited.
    next?.click();
  };
  return (
    <div className="briefing-card-options" role="radiogroup" aria-label={label} onKeyDown={onKeyDown}>
      {options.map((option, index) => (
        <button
          key={option.id}
          type="button"
          role="radio"
          aria-checked={option.id === value}
          tabIndex={index === Math.max(chosen, 0) ? 0 : -1}
          className={`briefing-card-option${option.id === value ? ' is-selected' : ''}`}
          onClick={() => onChoose(option.id)}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}
