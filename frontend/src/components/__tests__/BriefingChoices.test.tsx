import { describe, it, expect } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { BriefingChoices } from '../BriefingChoices';

function Host() {
  const [value, setValue] = useState<'a' | 'b' | 'c'>('a');
  return (
    <BriefingChoices
      label="Which one?" value={value} onChoose={setValue}
      options={[{ id: 'a', label: 'One' }, { id: 'b', label: 'Two' }, { id: 'c', label: 'Three' }]}
    />
  );
}

describe('BriefingChoices', () => {
  it('is one Tab stop, and the arrows move the choice and wrap', async () => {
    const user = userEvent.setup();
    render(<Host />);
    await user.tab();
    expect(screen.getByRole('radio', { name: 'One' })).toHaveFocus();
    await user.keyboard('{ArrowRight}');
    expect(screen.getByRole('radio', { name: 'Two' })).toHaveFocus();
    expect(screen.getByRole('radio', { name: 'Two' })).toBeChecked();
    await user.keyboard('{ArrowLeft}{ArrowLeft}');
    expect(screen.getByRole('radio', { name: 'Three' })).toBeChecked();
    await user.tab();
    expect(document.body).toHaveFocus();
  });
});
