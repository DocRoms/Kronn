import { describe, expect, it } from 'vitest';
import { mediaRunDetails } from '../mediaRunResult';

describe('mediaRunDetails', () => {
  it('keeps measured zero cost and false BYOK while omitting unavailable media details', () => {
    const details = mediaRunDetails({
      schema_version: 1, modality: 'video', cost_usd: 0, is_byok: false,
      width: 0, height: null, media_duration_ms: -1, reference_mode: 'unknown',
    });
    expect(details).toStrictEqual({
      modality: 'video', costUsd: 0, isByok: false, referenceAssetIds: [],
    });
  });

  it('keeps dimensions and ordered references without inventing a charge', () => {
    const details = mediaRunDetails({
      schema_version: 1, modality: 'image', width: 800, height: 600,
      reference_asset_ids: ['b', null, 'a'], reference_mode: 'reference',
    });
    expect(details).toStrictEqual({
      modality: 'image', width: 800, height: 600,
      referenceAssetIds: ['b', 'a'], referenceMode: 'reference',
    });
  });
});
