import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { ConfirmDialog } from '../components/ui/ConfirmDialog';
import { useT } from '../lib/I18nContext';
import { guardForms, registerForm, type OpenForm } from '../lib/unsavedForms';

export interface DirtyFormOptions {
  /** Every value the user can edit, as plain data. */
  current: unknown;
  /** What the form starts from, when the caller knows it better than the values
   *  first shown (a record saved again behind the form). */
  initial?: unknown;
  /** Saves the form; false when nothing was saved. Absent while the form
   *  cannot be saved: the question then offers no Save. */
  save?: (() => Promise<boolean>) | undefined;
  /** The form is on screen (default true). */
  enabled?: boolean;
  /** Changes when the form shows another record: its values are the new start. */
  resetKey?: unknown;
}

interface Pending {
  leave: (saved: boolean) => void;
  stay?: (() => void) | undefined;
}

export interface DirtyForm {
  isDirty: boolean;
  /** Runs `action`, after asking when the form was modified. */
  guard: (action: () => void) => void;
  /** Saves, and starts again from what was saved: the form may stay open. */
  save: () => Promise<boolean>;
  /** Freezes the form while `work` sends it: what would be typed meanwhile
   *  would be lost when it closes. */
  hold: <T>(work: () => Promise<T>) => Promise<T>;
  /** What is entered no longer matters: leaving asks nothing. */
  release: () => void;
  /** Spread on the form's root: until the user acts in it, a value that
   *  changes is a default being filled in, not input. */
  track: {
    inert: boolean;
    onChangeCapture: () => void;
    onClickCapture: () => void;
    onKeyDownCapture: () => void;
    onPasteCapture: () => void;
    onDropCapture: () => void;
  };
  /** Render once in the form. */
  dialog: ReactNode;
  /** For `guardForms`. */
  handle: OpenForm;
}

/** KT-1909 — a form that never loses input in silence: Cancel, Escape and the
 *  cross go through `guard`, another row and a navigation through
 *  `guardOpenForms`, closing the browser tab through `beforeunload`. */
export function useDirtyForm({ current, initial, save, enabled = true, resetKey }: DirtyFormOptions): DirtyForm {
  const { t } = useT();
  const currentKey = JSON.stringify(current) ?? '';
  const startKey = JSON.stringify([enabled, resetKey ?? null]);
  const [start, setStart] = useState({ key: startKey, value: currentKey, touched: false });
  if (start.key !== startKey) setStart({ key: startKey, value: currentKey, touched: false });
  else if (!start.touched && start.value !== currentKey) setStart({ ...start, value: currentKey });
  const isDirty = enabled && start.key === startKey && start.touched
    && (initial === undefined ? start.value : JSON.stringify(initial)) !== currentKey;

  const [pending, setPending] = useState<Pending | null>(null);
  const pendingRef = useRef<Pending | null>(null);
  const latest = useRef({ isDirty, currentKey, save });
  // The input the user chose to discard: leaving with it asks no second time.
  const discarded = useRef<string | null>(null);
  useLayoutEffect(() => {
    latest.current = { isDirty, currentKey, save };
    if (discarded.current !== currentKey) discarded.current = null;
  });

  const setQuestion = useCallback((next: Pending | null) => {
    pendingRef.current = next;
    setPending(next);
  }, []);

  const release = useCallback(() => { discarded.current = latest.current.currentKey; }, []);
  const form = useMemo<OpenForm>(() => ({
    release,
    dirty: () => latest.current.isDirty && discarded.current !== latest.current.currentKey,
    ask: (leave, stay) => {
      pendingRef.current?.stay?.();
      setQuestion({ leave, stay });
    },
  }), [release, setQuestion]);

  useLayoutEffect(() => registerForm(form), [form]);
  useEffect(() => () => {
    pendingRef.current?.stay?.();
    pendingRef.current = null;
  }, []);

  useEffect(() => {
    if (!isDirty) return undefined;
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      if (form.dirty()) event.preventDefault();
    };
    window.addEventListener('beforeunload', onBeforeUnload);
    return () => window.removeEventListener('beforeunload', onBeforeUnload);
  }, [isDirty, form]);

  const guard = useCallback((action: () => void) => {
    guardForms([form], () => action());
  }, [form]);

  const [held, setHeld] = useState(false);
  const focused = useRef<Element | null>(null);
  const hold = useCallback(async <T,>(work: () => Promise<T>): Promise<T> => {
    focused.current = document.activeElement;
    setHeld(true);
    try {
      return await work();
    } finally {
      setHeld(false);
    }
  }, []);
  // An inert form loses the focus: give it back when the form stays open.
  useEffect(() => {
    if (held || !focused.current) return;
    if (document.activeElement === document.body && focused.current instanceof HTMLElement) focused.current.focus();
    focused.current = null;
  }, [held]);

  const saveForm = useCallback(async (): Promise<boolean> => {
    const savedKey = latest.current.currentKey;
    const { save: persist } = latest.current;
    if (!persist || !(await hold(persist))) return false;
    discarded.current = savedKey;
    setStart(previous => ({ ...previous, value: savedKey }));
    return true;
  }, [hold]);

  const track = useMemo(() => {
    const touch = () => setStart(previous => (previous.touched ? previous : { ...previous, touched: true }));
    return { inert: held, onChangeCapture: touch, onClickCapture: touch, onKeyDownCapture: touch, onPasteCapture: touch, onDropCapture: touch };
  }, [held]);

  const keepEditing = () => {
    const question = pendingRef.current;
    setQuestion(null);
    question?.stay?.();
  };
  const discard = () => {
    const question = pendingRef.current;
    setQuestion(null);
    question?.leave(false);
  };
  const saveAndLeave = async () => {
    const question = pendingRef.current;
    setQuestion(null);
    if (!(await saveForm())) {
      question?.stay?.();
      return;
    }
    // The page first shows what it just saved, then leaves it.
    setTimeout(() => question?.leave(true), 0);
  };

  const dialog = pending ? (
    <ConfirmDialog
      open
      title={t('form.unsaved.title')}
      message={t('form.unsaved.message')}
      cancelLabel={t('form.unsaved.keep')}
      onCancel={keepEditing}
      {...(save ? {
        tone: 'primary' as const,
        confirmLabel: t('form.unsaved.save'),
        onConfirm: () => void saveAndLeave(),
        otherAction: { label: t('form.unsaved.discard'), onSelect: discard },
      } : { confirmLabel: t('form.unsaved.discard'), onConfirm: discard })}
    />
  ) : null;

  return { isDirty, guard, save: saveForm, hold, release, track, dialog, handle: form };
}

export type DirtyFormFrame = Pick<DirtyForm, 'guard' | 'hold' | 'track' | 'dialog'>;

/** Two forms on one surface: leaving it asks for each one modified. */
export function bothForms(first: DirtyForm, second: DirtyForm): DirtyFormFrame {
  const both = (event: Exclude<keyof DirtyForm['track'], 'inert'>) => () => { first.track[event](); second.track[event](); };
  return {
    guard: action => guardForms([first.handle, second.handle], () => action()),
    hold: first.hold,
    track: {
      inert: first.track.inert || second.track.inert,
      onChangeCapture: both('onChangeCapture'),
      onClickCapture: both('onClickCapture'),
      onKeyDownCapture: both('onKeyDownCapture'),
      onPasteCapture: both('onPasteCapture'),
      onDropCapture: both('onDropCapture'),
    },
    dialog: <>{first.dialog}{second.dialog}</>,
  };
}
