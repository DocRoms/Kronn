import type { ApiDefaultHeader, ApiEndpoint, CustomApiField, CustomApiPayload } from '../types/generated';
import { SECRET_MASK, isKnownNonSensitiveHeader, isPlaceholder } from '../lib/assistantSecrets';

export type Translator = (key: string, ...args: (string | number)[]) => string;

export interface CustomApiFormSnapshot {
  name: string;
  base_url: string;
  description: string;
  docs_url: string;
  fields: CustomApiField[];
  endpoints: ApiEndpoint[];
  default_headers: ApiDefaultHeader[];
  test_endpoint?: string | null;
}

export function buildSystemPrompt(t: Translator): string {
  return `${t('mcp.custom.helper.sys.role')}

${t('mcp.custom.helper.sys.boundaries')}

${t('mcp.custom.helper.sys.action')}

${t('mcp.custom.helper.sys.format')}

KRONN:APPLY
\`\`\`json
{
  "name": "Salesforce Sales API",
  "base_url": "https://my-org.salesforce.com/services/data/v59.0",
  "description": "REST API for Salesforce Sales objects (Account, Contact, Opportunity)",
  "docs_url": "https://developer.salesforce.com/docs/atlas.en-us.api_rest.meta/api_rest/",
  "fields": [
    {"label": "Bearer Token", "value": ""},
    {"label": "Org ID", "value": ""}
  ],
  "endpoints": [
    {"path": "/sobjects/Account", "method": "GET", "description": "List accounts"},
    {"path": "/sobjects/Contact", "method": "POST", "description": "Create contact"},
    {"path": "/query", "method": "GET", "description": "SOQL query"}
  ],
  "default_headers": [
    {"name": "Accept", "value": "application/json"}
  ],
  "test_endpoint": "/sobjects/Account"
}
\`\`\`

${t('mcp.custom.helper.sys.endpoints')}

${t('mcp.custom.helper.sys.headers')}

${t('mcp.custom.helper.sys.testEndpoint')}

${t('mcp.custom.helper.sys.verify')}

${t('mcp.custom.helper.sys.partial')}

${t('mcp.custom.helper.sys.style')}

${t('mcp.custom.helper.sys.starter')}`;
}

export function buildContextBlock(snapshot: CustomApiFormSnapshot, t: Translator): string {
  const fieldsLine = snapshot.fields.length === 0
    ? t('mcp.custom.helper.ctx.noFields')
    : snapshot.fields.map(f => `  - ${f.label || '(blank)'}${f.value ? ' ✓' : ' (empty)'}`).join('\n');
  const endpointsLine = snapshot.endpoints.length === 0
    ? t('mcp.custom.helper.ctx.noEndpoints')
    : snapshot.endpoints.slice(0, 5).map(e => `  - ${e.method} ${e.path}`).join('\n')
      + (snapshot.endpoints.length > 5 ? `\n  - … (+${snapshot.endpoints.length - 5})` : '');
  const declaredHeaders = snapshot.default_headers.filter(h => h.name.trim());
  const headersLine = declaredHeaders.length === 0
    ? t('mcp.custom.helper.ctx.noHeaders')
    // A literal value may be a credential: only references and known
    // non-sensitive headers show theirs (KT-1041).
    : declaredHeaders.map(h => (headerValueIsShareable(h)
      ? `  - ${h.name}: ${h.value}`
      : `  - ${h.name}${h.value.trim() ? ' ✓' : ' (empty)'}`)).join('\n');
  // The description travels apart: the server places it as an agent reads
  // it stored (KT-2343).
  return `${t('mcp.custom.helper.ctx.header')}
- name        : ${snapshot.name || t('mcp.custom.helper.ctx.empty')}
- base_url    : ${snapshot.base_url || t('mcp.custom.helper.ctx.empty')}
- docs_url    : ${snapshot.docs_url || t('mcp.custom.helper.ctx.empty')}
- fields      :
${fieldsLine}
- endpoints   :
${endpointsLine}
- default_headers :
${headersLine}
- test_endpoint : ${snapshot.test_endpoint || t('mcp.custom.helper.ctx.empty')}`;
}

function headerValueIsShareable(header: ApiDefaultHeader): boolean {
  return isPlaceholder(header.value) || isKnownNonSensitiveHeader(header.name);
}

/** Values typed in the form that must never reach the kept conversation. */
export function customApiSecrets(snapshot: CustomApiFormSnapshot): string[] {
  return [
    ...snapshot.fields.map(f => f.value),
    ...snapshot.default_headers.filter(h => !headerValueIsShareable(h)).map(h => h.value),
  ].filter(value => value.trim() !== '');
}

/** What Apply writes into the form. */
const APPLIED_KEYS = [
  'name', 'base_url', 'description', 'docs_url', 'fields', 'endpoints', 'default_headers', 'test_endpoint',
];

/** What a model writes for a value it read masked: Kronn's `***` (also in
 *  `***REDACTED***`), escaped or as other common placeholders (KT-2343). */
const MASK_SHAPES = [SECRET_MASK, '\\*\\*\\*', '[REDACTED]', '•••'];

function holdsMask(value: unknown): boolean {
  if (typeof value === 'string') {
    const upper = value.toUpperCase();
    return MASK_SHAPES.some(shape => upper.includes(shape));
  }
  if (Array.isArray(value)) return value.some(holdsMask);
  if (value !== null && typeof value === 'object') return Object.values(value).some(holdsMask);
  return false;
}

/** Heads a sent message whose description the server placed masked: it
 *  writes the message's first line (KT-2343). */
export const MASKED_DESCRIPTION_HEADER = '=== DESCRIPTION (sensitive values masked) ===';
/** The same, when the description was placed as sent. */
export const DESCRIPTION_HEADER = '=== DESCRIPTION ===';

/** Whether the server placed the description of this stored message masked. */
export function descriptionWasMasked(content: string): boolean {
  return content.startsWith(`${MASKED_DESCRIPTION_HEADER}\n`);
}

/** A stored helper message as the person reads it: the description header
 *  the server wrote, in English for the model, shown in the person's
 *  language, on a paragraph of its own above the indented description. */
export function localizeDescriptionHeader(content: string, t: Translator): string {
  const headers: [string, string][] = [
    [MASKED_DESCRIPTION_HEADER, 'mcp.custom.helper.descriptionHeaderMasked'],
    [DESCRIPTION_HEADER, 'mcp.custom.helper.descriptionHeader'],
  ];
  for (const [header, key] of headers) {
    if (content.startsWith(`${header}\n`)) return `${t(key)}\n${content.slice(header.length)}`;
  }
  return content;
}

/** The proposed fields Apply leaves out: saved, the mask would replace what
 *  is stored. Once the assistant received the description masked, a proposed
 *  description is left out whatever its text. */
export function maskedProposalFields(parsed: Record<string, unknown>, descriptionMasked = false): string[] {
  return APPLIED_KEYS.filter(key => (
    (key === 'description' && descriptionMasked && parsed[key] !== undefined && parsed[key] !== null)
    || holdsMask(parsed[key])
  ));
}

// Field names follow the API contract. Values still need validation before use.
type ProposalFields<T> = Partial<Record<keyof T, unknown>>;

export function applyToCustomForm(
  proposal: Record<string, unknown>,
  descriptionMasked = false,
): Partial<CustomApiPayload> {
  const masked = maskedProposalFields(proposal, descriptionMasked);
  const parsed: ProposalFields<CustomApiPayload> = Object.fromEntries(
    Object.entries(proposal).filter(([key]) => !masked.includes(key)),
  );
  const updates: Partial<CustomApiPayload> = {};
  if (typeof parsed.name === 'string') updates.name = parsed.name;
  if (typeof parsed.base_url === 'string') updates.base_url = parsed.base_url;
  if (typeof parsed.description === 'string') updates.description = parsed.description;
  if (typeof parsed.docs_url === 'string') updates.docs_url = parsed.docs_url;
  if (Array.isArray(parsed.fields)) {
    const fields: CustomApiField[] = [];
    for (const raw of parsed.fields) {
      if (raw && typeof raw === 'object' && 'label' in raw) {
        const field: ProposalFields<CustomApiField> = raw;
        if (typeof field.label === 'string' && field.label.trim()) {
          fields.push({
            label: field.label,
            value: typeof field.value === 'string' ? field.value : '',
          });
        }
      }
    }
    if (fields.length > 0) updates.fields = fields;
  }
  if (Array.isArray(parsed.endpoints)) {
    const endpoints: ApiEndpoint[] = [];
    for (const raw of parsed.endpoints) {
      if (raw && typeof raw === 'object' && 'path' in raw) {
        const endpoint: ProposalFields<ApiEndpoint> = raw;
        if (typeof endpoint.path === 'string' && endpoint.path.trim()) {
          endpoints.push({
            path: endpoint.path.trim(),
            method: typeof endpoint.method === 'string' && endpoint.method.trim()
              ? endpoint.method.trim().toUpperCase()
              : 'GET',
            description: typeof endpoint.description === 'string' ? endpoint.description : '',
          });
        }
      }
    }
    if (endpoints.length > 0) updates.endpoints = endpoints;
  }
  if (Array.isArray(parsed.default_headers)) {
    const headers: ApiDefaultHeader[] = [];
    for (const raw of parsed.default_headers) {
      if (!raw || typeof raw !== 'object') continue;
      const header: ProposalFields<ApiDefaultHeader> = raw;
      if (typeof header.name !== 'string' || !header.name.trim()) continue;
      // Credentials belong to the auth section; the backend refuses them too.
      if (header.name.trim().toLowerCase() === 'authorization') continue;
      headers.push({
        name: header.name.trim(),
        value: typeof header.value === 'string' ? header.value.trim() : '',
      });
    }
    if (headers.length > 0) updates.default_headers = headers;
  }
  if (typeof parsed.test_endpoint === 'string' && parsed.test_endpoint.trim()) {
    updates.test_endpoint = parsed.test_endpoint.trim();
  }
  return updates;
}
