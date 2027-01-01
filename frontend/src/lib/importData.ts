// KT-1820 — what the person chose for the data an import brings beside the data already here.
import type { DataImportAction, DataImportChoice, ImportedData } from '../types/generated';

/** What the person picked for one dataset, whose values here were `seen`. Replacing waits for their confirmation. */
export interface DataPick { action: DataImportAction; seen: string; key?: string; confirmed?: boolean }
export type DataPicks = Record<string, DataPick>;

export const dataKey = (item: Pick<ImportedData, 'page_id' | 'dataset'>) => `${item.page_id}:${item.dataset}`;

/** The pick for this dataset, unless its values changed since, or it is that of another copy. */
export function pickOf(item: ImportedData, picks: DataPicks): DataPick | undefined {
  const pick = picks[dataKey(item)];
  return pick?.seen === item.seen ? pick : undefined;
}

export function dataChoices(data: ImportedData[], picks: DataPicks): DataImportChoice[] {
  return data.flatMap(item => {
    const pick = pickOf(item, picks);
    return pick && pick.action !== 'keep'
      ? [{ page_id: item.page_id, dataset: item.dataset, action: pick.action, seen: pick.seen, ...(pick.action === 'merge' && pick.key ? { key: pick.key } : {}) }]
      : [];
  });
}

export const dataPending = (data: ImportedData[], picks: DataPicks) =>
  data.some(item => {
    const pick = pickOf(item, picks);
    return pick?.action === 'replace' && !pick.confirmed;
  });
