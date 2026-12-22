import { describe, expect, it } from 'vitest';
import { render } from '@testing-library/react';
import { takeReactTreeErrors } from './reactTreeGuard';

describe('react tree guard (KT-2300)', () => {
  it('records two siblings with one key, naming the key', () => {
    render(<div>{['a', 'b'].map(name => <span key="same">{name}</span>)}</div>);
    // Drained here so the setup's afterEach does not fail this test.
    expect(takeReactTreeErrors()).toEqual([expect.stringContaining('two children with the same key, `same`')]);
  });

  it('records a list child without a key', () => {
    // oxlint-disable-next-line react/jsx-key -- the missing key is what this test records
    render(<ul>{['a', 'b'].map(name => <li>{name}</li>)}</ul>);
    expect(takeReactTreeErrors()).toEqual([expect.stringContaining('unique "key" prop')]);
  });
});
