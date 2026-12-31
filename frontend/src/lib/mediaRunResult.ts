import type { MediaJobSettings, MediaReferenceMode } from './api';
import type { MediaRecipe } from '../types/generated';

// Reads the media fields a run carries, defensively.
//
// The projection is versioned by the backend (`schema_version: 1`), and every
// optional field is ABSENT until measured — a running generation has no cost
// and no dimensions because nothing has been billed or produced, not because
// they are zero. A malformed or missing result must therefore degrade to "no
// media details", never to zeros.

/** The only projection version this reader understands. A newer backend must
 * not be interpreted through older assumptions: fields could have changed
 * meaning, and rendering them anyway would misreport a real generation. */
export const MEDIA_RUN_SCHEMA_VERSION = 1;

export type MediaRunModality = 'image' | 'video';

export interface MediaRetry {
  prompt: string;
  modality: MediaRunModality;
  slotKey?: string;
  model?: string;
  requested?: MediaJobSettings;
  reference?: { assetIds: string[]; mode: MediaReferenceMode };
}

export type MediaRunDetails = {
  /** `file`: what a saved ComfyUI workflow makes, a 3D model or a sound. */
  modality: MediaRunModality | 'file';
  costUsd?: number;
  isByok?: boolean;
  width?: number;
  height?: number;
  durationMs?: number;
  assetId?: string;
  /** The model that ran, when the run says so. */
  model?: string;
  /** What it ran with, seed included. Absent on an older generation. */
  recipe?: MediaRecipe;
  /** The sources it was asked on first and that could not serve it. */
  movedFrom?: string[];
  /** The pictures this generation started from, when it did. Ordered as the
   *  caller chose them: providers weigh references by position. */
  referenceAssetIds: string[];
  referenceMode?: 'first_frame' | 'last_frame' | 'reference';
};

function positive(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : undefined;
}

/** `null` when the run carries no usable media projection. */
export function mediaRunDetails(result: unknown): MediaRunDetails | null {
  if (!result || typeof result !== 'object') return null;
  const raw = result as Record<string, unknown>;
  // The version is checked, not merely advertised: an absent or unknown one
  // means this reader cannot vouch for the field meanings, so it declines
  // rather than displaying values it may be misinterpreting.
  if (raw['schema_version'] !== MEDIA_RUN_SCHEMA_VERSION) return null;
  const modality = raw['modality'];
  if (modality !== 'image' && modality !== 'video' && modality !== 'file') return null;
  const width = positive(raw['width']);
  const height = positive(raw['height']);
  const durationMs = positive(raw['media_duration_ms']);
  const referenceMode = raw['reference_mode'];
  return {
    modality,
    // 0 USD is legitimate under BYOK, so only the type is checked here.
    ...(typeof raw['cost_usd'] === 'number' && Number.isFinite(raw['cost_usd']) ? { costUsd: raw['cost_usd'] } : {}),
    ...(typeof raw['is_byok'] === 'boolean' ? { isByok: raw['is_byok'] } : {}),
    ...(width === undefined ? {} : { width }),
    ...(height === undefined ? {} : { height }),
    ...(durationMs === undefined ? {} : { durationMs }),
    ...(typeof raw['asset_id'] === 'string' && raw['asset_id'] ? { assetId: raw['asset_id'] } : {}),
    ...(typeof raw['model'] === 'string' && raw['model'] ? { model: raw['model'] } : {}),
    ...(raw['recipe'] && typeof raw['recipe'] === 'object' ? { recipe: raw['recipe'] as MediaRecipe } : {}),
    ...(Array.isArray(raw['moved_from']) && raw['moved_from'].length
      ? { movedFrom: raw['moved_from'].filter((id): id is string => typeof id === 'string') } : {}),
    // Both forms are read: runs published before a generation could start
    // from several pictures still name their source.
    referenceAssetIds: Array.isArray(raw['reference_asset_ids'])
      ? raw['reference_asset_ids'].filter((id): id is string => typeof id === 'string' && !!id)
      : typeof raw['reference_asset_id'] === 'string' && raw['reference_asset_id']
        ? [raw['reference_asset_id']]
        : [],
    // An unknown mode is dropped rather than shown: a label invented for a
    // value we cannot name would describe the generation wrongly.
    ...(referenceMode === 'first_frame' || referenceMode === 'last_frame' || referenceMode === 'reference'
      ? { referenceMode } : {}),
  };
}

const ANCHOR = 'kronn-media-anchor:';

/** KT-2757 — the batch a message stands for, if it stands for one. */
export function mediaBatchOf(sourceMessageId: string | null | undefined): string | null {
  return sourceMessageId?.startsWith(`${ANCHOR}mbatch-`) ? sourceMessageId.slice(ANCHOR.length) : null;
}
