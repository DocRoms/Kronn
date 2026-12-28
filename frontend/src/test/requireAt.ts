/** A missing fixture entry must fail the test, even for negative assertions.
 * Negative indices count from the end, like Array.at. */
export function requireAt<T>(items: readonly T[], index: number): T {
  const item = items.at(index);
  if (item === undefined) throw new Error('Expected an entry at index ' + index + ' in a list of length ' + items.length);
  return item;
}
