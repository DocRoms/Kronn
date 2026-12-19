import { render, screen } from '@testing-library/react';
import { expect, it } from 'vitest';
import { FileMarkdown } from '../FileMarkdown';

it('keeps front matter, limits links to the web and never loads embedded images', () => {
  const text = [
    '---', 'name: demo', '---', '# Demo', '',
    '[external](https://example.org) [local](./private) [unsafe](javascript:alert)',
    '![caption](https://example.org/tracker)', '', '<img src="local">',
  ].join('\n');
  const { container } = render(<FileMarkdown text={text} />);
  expect(screen.getByText('name: demo').tagName).toBe('PRE');
  expect(screen.getByRole('heading', { name: 'Demo' })).toBeVisible();
  expect(screen.getByRole('link')).toHaveAttribute('rel', 'noopener noreferrer');
  expect(screen.getByRole('link')).toHaveAccessibleName('external');
  expect(screen.getByText('caption')).toBeVisible();
  expect(container.querySelector('img')).toBeNull();
});
