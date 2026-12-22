import { linkify } from '../../lib/linkify';
import type { McpDefinition } from '../../types/generated';

/** What the catalogue says about signing in, translated when the UI has it. */
export function PluginCredentialHelp({ definition, t }: {
  definition: Pick<McpDefinition, 'id' | 'token_help'> | null | undefined;
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  if (!definition?.token_help) return null;
  const helpKey = `mcp.help.${definition.id}`;
  const translated = t(helpKey);
  return (
    <p className="mcp-credential-help" style={{ whiteSpace: 'pre-wrap' }}>
      {linkify(translated !== helpKey ? translated : definition.token_help)}
    </p>
  );
}
