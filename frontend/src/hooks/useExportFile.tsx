import { useCallback, useRef, useState, type ReactNode } from 'react';
import { ExportCitedDialog } from '../components/ExportCitedDialog';
import { exportsApi } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import { citedIn } from '../lib/exportReport';
import { useT } from '../lib/I18nContext';
import { redactedFieldsIn } from '../lib/redactedFields';
import { isStrongDeclined } from '../lib/strongConfirm';
import { localizedRefusal } from '../lib/userError';
import type { CitedObject, ExportDataChoice, ExportedData, ExportedKind, ExportKeepPreview } from '../types/generated';

export interface ExportedFile { filename: string; blob: Blob }

/** What is exported: `build` gives its file, every secret masked, without the
 *  cited objects of `excluded` and with the offered ones of `added`. */
export interface ExportSource {
  kind: ExportedKind;
  id: string;
  build: (excluded: string[], added: string[]) => Promise<ExportedFile>;
  /** The file leaves: downloads it and says so. */
  finish: (file: ExportedFile) => void | Promise<void>;
}

interface PendingExport {
  source: ExportSource;
  file: ExportedFile;
  cited: CitedObject[];
  choice: Choice;
  /** KT-2580 — the values the file masks, and the ones the user keeps. */
  offer: ExportKeepPreview | null;
  /** KT-1820 — the datasets of the file, and what the user chose for them. */
  data: ExportedData[];
  /** What changed while the dialog was open: a choice was dropped. */
  notice: string | null;
}

/** The objects the file leaves out, and those it adds. */
interface Choice { exclude: string[]; include: string[]; data: ExportDataChoice[] }
const UNCHANGED: Choice = { exclude: [], include: [], data: [] };

/** What the dialog shows, read at once: with masked values, the server gives the
 *  file and its choices together, so the summary, the choices and what the
 *  approval stands for are of one content. */
async function read(source: ExportSource, { exclude, include, data }: Choice, keep: string[]) {
  const offer = await exportsApi.preview({ kind: source.kind, id: source.id, exclude, include, keep, data });
  const file = { filename: offer.filename, blob: new Blob([offer.content], { type: 'application/json' }) };
  return { file, cited: citedIn(offer.content), data: offer.data, offer: offer.choices.length + offer.not_listed > 0 ? offer : null };
}

async function readFile(source: ExportSource, { exclude, include }: Choice) {
  const file = await source.build(exclude, include);
  const text = await file.blob.text();
  return { file, cited: citedIn(text), data: [], asks: redactedFieldsIn(text).length > 0 || hasData(text) };
}

interface WithDatasets { datasets?: unknown[] }
/** Whether an Artifact of the file has data, for the user to see what leaves of it. */
function hasData(text: string): boolean {
  const file = JSON.parse(text) as { artifact?: WithDatasets; referenced_artifacts?: WithDatasets[]; referenced_pages?: WithDatasets[] };
  return [file.artifact, ...(file.referenced_artifacts ?? []), ...(file.referenced_pages ?? [])]
    .some(page => (page?.datasets?.length ?? 0) > 0);
}

/** The formats Kronn read from the values, as the file that leaves shows them. */
async function acceptFormats({ data, choice }: PendingExport) {
  const formats = data.filter(item => !item.declared && item.fields.length > 0).map(item => ({
    seen: item.seen,
    choice: choice.data.find(own => own.page_id === item.page_id && own.dataset === item.dataset)
      ?? { page_id: item.page_id, dataset: item.dataset, values: false, maps: [] },
  }));
  // The file is complete without it: the next export reads the formats again.
  if (formats.length > 0) await exportsApi.acceptFormats({ formats }).catch(() => undefined);
}

/**
 * An export, from the click to the file. It leaves at once when it cites
 * nothing by id and masks nothing; else a dialog says what it carries
 * (KT-2206) and lists the masked values, each of which the user may keep
 * (KT-2580). The masked file is the one built first; the one that keeps values
 * is written by the server, for the confirmation code, when it downloads.
 * Nothing chosen outlives the dialog.
 */
export function useExportFile(): { start: (source: ExportSource) => Promise<void>; dialog: ReactNode } {
  const { t, tp, locale } = useT();
  const [pending, setPending] = useState<PendingExport | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The latest request: an older answer, or one that lands after the dialog closed, is dropped.
  const latest = useRef(0);

  const close = () => {
    latest.current += 1;
    setBusy(false);
    setError(null);
    setPending(null);
  };

  const start = useCallback(async (source: ExportSource) => {
    const request = ++latest.current;
    try {
      const { asks, ...plain } = await readFile(source, UNCHANGED);
      // The masked file can leave whatever the list of its values answers.
      let failed: unknown = null;
      const shown = asks
        ? await read(source, UNCHANGED, []).catch(cause => { failed = cause; return { ...plain, offer: null }; })
        : { ...plain, offer: null };
      if (request !== latest.current) return;
      if (shown.cited.length === 0 && shown.data.length === 0 && !shown.offer && !failed) {
        await source.finish(shown.file);
        return;
      }
      setError(failed ? t('exp.keep.listFailed', localizedRefusal(failed, t, tp, locale)) : null);
      setPending({ source, ...shown, choice: UNCHANGED, notice: null });
    } catch (cause) {
      if (request === latest.current) throw cause;
    }
  }, [t, tp, locale]);

  /** The dialog's file and choices again, after one of them changed. */
  const rebuild = async (from: PendingExport, choice: Choice, keep: string[], notice: string | null = null) => {
    const request = ++latest.current;
    setBusy(true);
    setError(null);
    try {
      let shown: Pick<PendingExport, 'file' | 'cited' | 'offer' | 'data'>;
      if (from.offer || from.data.length > 0) shown = await read(from.source, choice, keep);
      else {
        const { asks, ...plain } = await readFile(from.source, choice);
        shown = asks ? await read(from.source, choice, keep) : { ...plain, offer: null };
      }
      if (request !== latest.current) return;
      // Without an authenticator the dialog says why nothing is kept any more.
      const dropped = keep.length > (shown.offer?.kept.length ?? 0) && shown.offer?.enrolled !== false;
      setPending({
        ...from, ...shown, choice,
        notice: dropped ? t('refusal.exportKeepChanged') : notice,
      });
    } catch (cause) {
      if (request === latest.current) setError(t('exp.cited.failed', localizedRefusal(cause, t, tp, locale)));
    } finally {
      if (request === latest.current) setBusy(false);
    }
  };

  const download = async (from: PendingExport) => {
    const { source, file, choice, offer } = from;
    if (!offer || offer.kept.length === 0) {
      close();
      await source.finish(file);
      await acceptFormats(from);
      return;
    }
    const request = ++latest.current;
    setBusy(true);
    setError(null);
    try {
      const kept = await exportsApi.kept(
        { kind: source.kind, id: source.id, ...choice, keep: offer.kept }, offer.approval, file.filename);
      if (request !== latest.current) return;
      close();
      await source.finish(kept);
      await acceptFormats(from);
    } catch (cause) {
      if (request !== latest.current) return;
      setBusy(false);
      // The code dialog was closed: the choices are still there.
      if (isStrongDeclined(cause)) return;
      const said = localizedRefusal(cause, t, tp, locale);
      if (cause instanceof ApiRequestError && ['export_keep_changed', 'not_enrolled'].includes(cause.code ?? '')) {
        // Every choice is made again, on what the export holds now.
        await rebuild(from, choice, [], said);
      } else setError(said);
    }
  };

  const dialog = pending && (
    <ExportCitedDialog
      cited={pending.cited}
      excluded={pending.choice.exclude}
      added={pending.choice.include}
      data={pending.data}
      dataChoices={pending.choice.data}
      busy={busy}
      error={error}
      notice={pending.notice}
      offer={pending.offer}
      onCancel={close}
      onChange={(exclude, include) => void rebuild(pending, { ...pending.choice, exclude, include }, pending.offer?.kept ?? [])}
      onData={data => void rebuild(pending, { ...pending.choice, data }, pending.offer?.kept ?? [])}
      onKeep={keep => void rebuild(pending, pending.choice, keep)}
      onDownload={() => void download(pending)}
    />
  );
  return { start, dialog };
}
