// 0.7.0 UX pass — generic file-import dropzone for Workflows / QPs.
// Combines a drag-and-drop area with a fallback file picker button.
// Reused on WorkflowsPage and QuickPromptsPage so the import UX is
// uniform.
//
// Design discipline:
//   - The component owns NO API logic — it just hands a parsed JSON
//     `content` string + optional preview to the caller via onFile.
//   - JSON validation is opportunistic here (we let the backend do the
//     authoritative check). Front-side we just confirm it parses + has
//     the right `kind` discriminator for the caller's expected type.
//   - Drag-over visual feedback is essential : a dropzone that doesn't
//     react when you hover a file feels broken (Marie noticed it on
//     similar UIs).

import { useState, useRef } from 'react';
import { Upload, FileArchive, FolderOpen, X } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { EXPORT_ACCEPT, droppedFiles, pickedFiles, readExport, type GivenFile } from '../../lib/exportFiles';
import { ApiRequestError } from '../../lib/apiRequestError';
import { refusalWithFallback, userError } from '../../lib/userError';
import { Button } from '../ui/Button';

export interface ImportDropzoneProps {
  /** Optional discriminator the file must contain (`"kronn.workflow"` or
   *  `"kronn.quick_prompt"`). Generic hosts can validate via `validateParsed`. */
  expectedKind?: string;
  /** Optional host-level validation for generic importers. Return a localized
   * error to keep the file in the dropzone, or null to accept it. */
  validateParsed?: (parsed: { kind: string; [k: string]: unknown }) => string | null;
  /** Called once the file is parsed + kind-validated. Caller decides
   *  whether to show a preview drawer, ask for project_id, or POST
   *  directly. The full parsed envelope is passed back so the caller
   *  can extract whatever it needs (e.g. preview steps, qp count). */
  onFile: (content: string, parsed: { kind: string; [k: string]: unknown }) => void;
  /** When set, the dropzone is rendered as part of a host drawer that
   *  has its own dismiss button — this hides our internal X. */
  embedded?: boolean;
  /** Called when the user clicks the X in standalone mode. */
  onCancel?: () => void;
}

export function ImportDropzone({
  expectedKind,
  validateParsed,
  onFile,
  embedded = false,
  onCancel,
}: ImportDropzoneProps) {
  const { t } = useT();
  const [error, setError] = useState<string | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const folderInputRef = useRef<HTMLInputElement>(null);

  const handleFiles = async (given: GivenFile[]) => {
    if (given.length === 0) return;
    setError(null);
    const [only] = given;
    if (given.length === 1 && only && !only.path.includes('/') && !/\.(json|zip)$/i.test(only.path)) {
      setError(t('imp.errorNotJson'));
      return;
    }
    let text: string;
    try {
      text = await readExport(given);
    } catch (cause) {
      setError(refusalWithFallback(cause, t, cause instanceof ApiRequestError ? userError(cause) : t('imp.errorReadFailed')));
      return;
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      setError(t('imp.errorJsonParse'));
      return;
    }
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
      setError(t('imp.errorInvalidExport'));
      return;
    }
    const envelope = parsed as { kind?: string; [k: string]: unknown };
    if (expectedKind && envelope.kind !== expectedKind) {
      setError(t('imp.errorWrongKind').replace('{expected}', expectedKind).replace('{got}', String(envelope.kind ?? '?')));
      return;
    }
    const validationError = validateParsed?.(envelope as { kind: string; [k: string]: unknown });
    if (validationError) {
      setError(validationError);
      return;
    }
    onFile(text, envelope as { kind: string; [k: string]: unknown });
  };

  const onPickFile = () => fileInputRef.current?.click();

  return (
    <div
      className="wf-import-dropzone"
      data-drag-over={dragOver}
      onDragEnter={(e) => { e.preventDefault(); setDragOver(true); }}
      onDragLeave={(e) => { e.preventDefault(); setDragOver(false); }}
      onDragOver={(e) => { e.preventDefault(); setDragOver(true); }}
      onDrop={(e) => {
        e.preventDefault();
        setDragOver(false);
        void droppedFiles(e.dataTransfer).then(handleFiles, () => setError(t('imp.errorReadFailed')));
      }}
    >
      {!embedded && onCancel && (
        <button
          className="wf-import-dropzone-close"
          onClick={onCancel}
          aria-label={t('imp.cancel')}
        ><X size={12} /></button>
      )}
      <Upload size={28} className="wf-import-dropzone-icon" />
      <div className="wf-import-dropzone-title">{t('imp.dropOrPick')}</div>
      <div className="wf-import-dropzone-hint">
        <FileArchive size={11} />
        <span>{t('imp.fileHint')}</span>
      </div>
      <div className="wf-import-dropzone-picks">
        <Button icon={<Upload size={14} />} onClick={onPickFile}>{t('imp.pickFile')}</Button>
        <Button icon={<FolderOpen size={14} />} onClick={() => folderInputRef.current?.click()}>{t('imp.pickFolder')}</Button>
      </div>
      <input
        ref={fileInputRef}
        type="file"
        accept={EXPORT_ACCEPT}
        style={{ display: 'none' }}
        onChange={(e) => {
          void handleFiles(pickedFiles(e.target.files));
          // Reset so picking the same file again retriggers the change event.
          e.target.value = '';
        }}
      />
      <input
        ref={folderInputRef}
        type="file"
        webkitdirectory=""
        aria-label={t('imp.pickFolder')}
        style={{ display: 'none' }}
        onChange={(e) => {
          void handleFiles(pickedFiles(e.target.files));
          e.target.value = '';
        }}
      />
      {error && <div className="wf-import-dropzone-error">{error}</div>}
    </div>
  );
}
