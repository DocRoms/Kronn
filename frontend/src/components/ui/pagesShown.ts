/** The first and last pages, the current one and its neighbours; `null` is a gap
 *  of two pages or more: a single hidden page is shown instead. */
export function pagesShown(page: number, last: number): (number | null)[] {
  const wanted = [...new Set([1, page - 1, page, page + 1, last])].filter(value => value >= 1 && value <= last).sort((a, b) => a - b);
  return wanted.flatMap((value, index) => {
    const before = wanted[index - 1] ?? value - 1;
    if (value - before === 1) return [value];
    return value - before === 2 ? [value - 1, value] : [null, value];
  });
}
