type OptionalKey<T> = {
  [K in keyof T]-?: object extends Pick<T, K> ? K : never
}[keyof T];

/**
 * Edit an optional field on a plain form value. Clearing a control removes
 * its override, even when the previous value already had the field.
 * Never strip null, false, zero or the empty string from API payloads.
 */
export function withOptionalField<T extends object, K extends OptionalKey<T>>(
  source: T, key: K, value: T[K],
): T {
  const next = { ...source };
  if (value === undefined) delete next[key];
  else next[key] = value;
  return next;
}
