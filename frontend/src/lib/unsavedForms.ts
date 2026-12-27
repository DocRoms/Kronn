/** KT-1909 — the forms on screen that hold unsaved input. A form registers
 *  through `useDirtyForm`; what would close it (another row, a tab, a
 *  navigation) goes through `guardOpenForms`. */
export interface OpenForm {
  dirty: () => boolean;
  /** Asks, then runs `leave` (told whether the form was saved) or `stay`. */
  ask: (leave: (saved: boolean) => void, stay?: () => void) => void;
  /** What it holds no longer matters: leaving asks nothing. */
  release: () => void;
}

const forms = new Set<OpenForm>();

export function registerForm(form: OpenForm): () => void {
  forms.add(form);
  return () => { forms.delete(form); };
}

export const hasUnsavedForm = (): boolean => [...forms].some(form => form.dirty());

/** Runs `leave` at once when nothing is unsaved in `open`, else once every
 *  modified form was saved or discarded. A discarded form stays protected until
 *  then: keeping the next one keeps it too. */
export function guardForms(open: Iterable<OpenForm>, leave: (saved: boolean) => void, stay?: () => void): void {
  const discarded = new Set<OpenForm>();
  const next = (saved: boolean) => {
    const form = [...open].find(candidate => !discarded.has(candidate) && candidate.dirty());
    if (!form) {
      discarded.forEach(candidate => candidate.release());
      leave(saved);
      return;
    }
    form.ask(savedNow => {
      if (!savedNow) discarded.add(form);
      next(saved || savedNow);
    }, stay);
  };
  next(false);
}

/** The same for every form on screen. */
export const guardOpenForms = (leave: (saved: boolean) => void, stay?: () => void): void => guardForms(forms, leave, stay);
