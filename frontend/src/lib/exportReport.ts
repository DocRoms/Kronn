import type { CitedObject, CitedPlace } from '../types/generated';

const isPlace = (place: unknown): place is CitedPlace =>
  typeof place === 'object' && place !== null
  && typeof (place as CitedPlace).owner === 'string'
  && ((place as CitedPlace).step == null || typeof (place as CitedPlace).step === 'string')
  && ((place as CitedPlace).workflow_id == null || typeof (place as CitedPlace).workflow_id === 'string');

/**
 * What an exported file says about the objects its steps cite (KT-2206): one
 * entry per object, read defensively from the `cited` list of `content` (a
 * workflow file) or of an already parsed Artifact bundle.
 */
export function citedIn(content: string | { cited?: unknown } | null | undefined): CitedObject[] {
  let parsed: unknown = content;
  if (typeof content === 'string') {
    try {
      parsed = JSON.parse(content);
    } catch {
      return [];
    }
  }
  const list = (parsed as { cited?: unknown } | null)?.cited;
  if (!Array.isArray(list)) return [];
  return list.filter((item): item is CitedObject =>
    typeof item === 'object' && item !== null
    && typeof (item as CitedObject).kind === 'string'
    && typeof (item as CitedObject).id === 'string'
    && typeof (item as CitedObject).name === 'string'
    && typeof (item as CitedObject).included === 'boolean'
    && typeof (item as CitedObject).missing === 'boolean'
    && Array.isArray((item as CitedObject).named_in)
    && (item as CitedObject).named_in.every(isPlace));
}

/** The steps that cite an object, and the workflows they belong to. */
export function citationCounts(object: CitedObject): { steps: number; workflows: number } {
  const steps = object.named_in.filter(place => place.step != null);
  const workflows = new Set(steps.map(place => place.workflow_id ?? place.owner));
  return { steps: steps.length, workflows: workflows.size };
}

/** `Workflow › step`, or the owner alone when it names the object itself. */
export function placeLabel(place: CitedPlace): string {
  return place.step != null ? `${place.owner} › ${place.step}` : place.owner;
}
