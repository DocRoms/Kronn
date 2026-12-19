// KT-2325 — a saved value the loaded catalog lacks: the field shows « ⚠ value »
// (see `notInCatalogLabel`), the explanation stays visible under it, read with it.
import { useId, type ReactNode } from 'react';
import './NotInCatalogField.css';

type T = (key: string, ...args: (string | number)[]) => string;

export function NotInCatalogHint({ id, t }: { id: string; t: T }) {
  return (
    <p id={id} className="text-xs text-ghost">
      <span aria-hidden="true">⚠ </span>{t('modelCatalog.notInCatalogHint')}
    </p>
  );
}

/** `children` renders the field, given the hint's id when the value is missing. */
export function NotInCatalogField({ missing, t, children }: {
  missing: boolean;
  t: T;
  children: (describedBy: string | undefined) => ReactNode;
}) {
  const id = useId();
  if (!missing) return children(undefined);
  return (
    <div className="not-in-catalog-field">
      {children(id)}
      <NotInCatalogHint id={id} t={t} />
    </div>
  );
}
