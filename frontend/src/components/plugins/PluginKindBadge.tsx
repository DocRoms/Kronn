import { useT } from '../../lib/I18nContext';
import type { PluginKind } from '../../lib/pluginKind';
import { PLUGIN_KIND_META } from './pluginKindMeta';

/**
 * KT-2020 — the kind badge of a registry card in the « add a plugin » form:
 * icon + short label, the tooltip explaining the kind. Label, icon and
 * tooltip all come from `PLUGIN_KIND_META`.
 */
export function RegistryKindBadge({ kind }: { kind: PluginKind }) {
  const { t } = useT();
  const { label, tooltip, Icon } = PLUGIN_KIND_META[kind];
  return (
    <span className={`mcp-kind-badge mcp-kind-badge-${kind}`} title={t(tooltip)}>
      <Icon size={9} aria-hidden="true" /> {t(label)}
    </span>
  );
}
