import { expect, it } from 'vitest';
import { withOptionalField } from '../withOptionalField';

interface Control {
  id: string;
  override?: null | string | number | boolean;
}

const initial: Control = { id: 'step', override: 'old' };

it('removes a cleared override without changing the saved value', () => {
  const edited = withOptionalField(initial, 'override', undefined);
  expect(edited).toStrictEqual({ id: 'step' });
  expect(initial.override).toBe('old');
});

it.each([null, '', 0, false])('keeps an explicit value of %j', value => {
  expect(withOptionalField(initial, 'override', value)).toStrictEqual({ id: 'step', override: value });
});
