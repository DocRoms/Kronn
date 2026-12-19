import type { ScanReasonCode } from '../../types/generated';
import type { UILocale } from '../../lib/i18n';
import { formatBytes } from '../../lib/weightFormat';

/** KT-2340 — the sentence of each reason Kronn codes; typed on the code union, so a
 *  new backend code does not type-check until it has one. `{0}` is the `max` value. */
export const SCAN_REASON_KEY: Readonly<Record<ScanReasonCode, string>> = {
  total_budget_exceeded: 'scan.reason.total_budget_exceeded',
  too_many_findings: 'scan.reason.too_many_findings',
  input_truncated: 'scan.reason.input_truncated',
  command_line_truncated: 'scan.reason.command_line_truncated',
  value_truncated: 'scan.reason.value_truncated',
  too_many_addresses: 'scan.reason.too_many_addresses',
  encoding_too_deep: 'scan.reason.encoding_too_deep',
  json_too_deep: 'scan.reason.json_too_deep',
  too_many_tools_to_compare: 'scan.reason.too_many_tools_to_compare',
  skill_link_too_long: 'scan.reason.skill_link_too_long',
  binary_file: 'scan.reason.binary_file',
  too_many_files: 'scan.reason.too_many_files',
  not_scanned_completely: 'scan.reason.not_scanned_completely',
  environment_unreadable: 'scan.reason.environment_unreadable',
  tools_not_read: 'scan.reason.tools_not_read',
  tools_list_incomplete: 'scan.reason.tools_list_incomplete',
  stored_scan_unreadable: 'scan.reason.stored_scan_unreadable',
  skill_md_unreadable: 'scan.reason.skill_md_unreadable',
  folder_budget_exceeded: 'scan.reason.folder_budget_exceeded',
  folder_file_partial: 'scan.reason.folder_file_partial',
  file_unreadable: 'scan.reason.file_unreadable',
  folder_unlisted: 'scan.reason.folder_unlisted',
  too_many_entries: 'scan.reason.too_many_entries',
  nested_too_deep: 'scan.reason.nested_too_deep',
  link_or_special_file: 'scan.reason.link_or_special_file',
};

/** The reasons whose `max` is a size in bytes. */
const BYTE_LIMITS: ReadonlySet<ScanReasonCode> = new Set<ScanReasonCode>([
  'total_budget_exceeded', 'input_truncated', 'command_line_truncated', 'value_truncated',
  'skill_link_too_long', 'folder_budget_exceeded', 'folder_file_partial',
]);

/** A reason's `max` in the interface's language: a size in its units, a count grouped. */
export function scanReasonLimit(code: ScanReasonCode, max: string | undefined, locale: UILocale): string {
  const value = Number(max);
  if (max === undefined || max.trim() === '' || !Number.isFinite(value)) return max ?? '';
  return BYTE_LIMITS.has(code) ? formatBytes(value, locale) : new Intl.NumberFormat(locale).format(value);
}
