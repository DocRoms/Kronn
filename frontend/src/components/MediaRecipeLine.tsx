// KT-2727 — what a generation ran with, on one line under the result: enough to
// ask for the same picture again. A value the source does not give is not shown.
import { formatStepDuration } from '../lib/agentRunProgress';
import type { MediaRecipe } from '../types/generated';

type T = (key: string, ...args: (string | number)[]) => string;

export function MediaRecipeLine({ recipe, t }: { recipe: MediaRecipe | null | undefined; t: T }) {
  const parts = !recipe ? [] : [
    recipe.seed === undefined ? null : t('disc.media.recipe.seed', recipe.seed),
    recipe.steps === undefined ? null : t('disc.media.recipe.steps', recipe.steps),
    recipe.cfg === undefined ? null : t('disc.media.recipe.cfg', recipe.cfg),
    recipe.sampler ? [recipe.sampler, recipe.scheduler].filter(Boolean).join(' / ') : null,
    recipe.denoise === undefined ? null : t('disc.media.recipe.denoise', recipe.denoise),
    recipe.width && recipe.height ? `${recipe.width} × ${recipe.height}` : null,
    recipe.took_ms === undefined ? null : t('disc.media.recipe.took', formatStepDuration(recipe.took_ms)),
    recipe.seamless ? t('disc.media.recipe.seamless') : null,
  ].filter((part): part is string => !!part);
  if (!parts.length) return null;
  return (
    <p className="disc-media-recipe" data-testid="media-recipe">
      {parts.map(part => <span key={part}>{part}</span>)}
      {recipe?.negative_prompt && <span>{t('disc.media.recipe.negative', recipe.negative_prompt)}</span>}
    </p>
  );
}
