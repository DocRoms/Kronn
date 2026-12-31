// KT-2729 — one saved ComfyUI workflow: where it comes from, what it takes, what it makes,
// what its ComfyUI lacks, then the confirmation a person alone can give.
import { useEffect, useRef, useState, type ChangeEvent } from 'react';
import { Trash2, Upload } from 'lucide-react';
import { mediaWorkflows } from '../../lib/api';
import { settingsRefusal } from '../../lib/userError';
import type {
  GraphInput, GraphMissing, GraphOutput, GraphPastRun, InspectedGraph, MediaModality, SavedGraph,
} from '../../types/generated';
import { useT } from '../../lib/I18nContext';
import { Button } from '../ui/Button';
import { Dialog } from '../ui/Dialog';
import { Field } from '../ui/Field';
import { IconButton } from '../ui/IconButton';
import { Notice } from '../ui/Notice';
import { Select } from '../ui/Select';
import { Switch } from '../ui/Switch';

interface Props {
  t: (key: string, ...args: (string | number)[]) => string;
  /** `null` imports a new one. */
  id: string | null;
  onClose: () => void;
  onSaved: () => void;
}

interface Checked { missing: GraphMissing[]; unreachable?: string | null | undefined; address: string }

type Nodes = Record<string, { class_type?: string; _meta?: { title?: string }; inputs?: Record<string, unknown> }>;

/** The fields of the graph that hold a value of their own, not a link to another node. */
function freeFields(graph: Nodes, inputs: GraphInput[]) {
  const used = new Set(inputs.flatMap(input => input.targets.map(target => `${target.node}\n${target.field}`)));
  return Object.entries(graph).flatMap(([node, { class_type, _meta, inputs: fields = {} }]) =>
    Object.entries(fields)
      .filter(([field, value]) => ['string', 'number', 'boolean'].includes(typeof value) && !used.has(`${node}\n${field}`))
      .map(([field, value]) => ({ node, field, value: value as string | number | boolean, title: _meta?.title ?? class_type ?? node })));
}

function inputFor({ field, value, node }: ReturnType<typeof freeFields>[number], taken: GraphInput[]): GraphInput {
  const base = field.toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '') || 'value';
  const names = new Set(taken.map(input => input.name));
  let name = base;
  for (let n = 2; names.has(name); n += 1) name = `${base}_${n}`;
  const kind = typeof value === 'string' ? 'text' : typeof value === 'boolean' ? 'boolean' : Number.isInteger(value) ? 'integer' : 'number';
  return { name, label: '', kind, default: value, targets: [{ node, field }] };
}

const replaced = <T,>(list: T[], at: number, change: Partial<T>) =>
  list.map((item, index) => (index === at ? { ...item, ...change } : item));

export function MediaWorkflowDialog({ t, id, onClose, onSaved }: Props) {
  const { locale } = useT();
  const [version, setVersion] = useState<SavedGraph | null>(null);
  const [checked, setChecked] = useState<Checked | null>(null);
  const [runs, setRuns] = useState<GraphPastRun[]>([]);
  const [endpoint, setEndpoint] = useState('');
  const [pasted, setPasted] = useState('');
  const [preparedBy, setPreparedBy] = useState<string | null>(null);
  const [busy, setBusy] = useState(id !== null);
  const fileInput = useRef<HTMLInputElement>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let gone = false;
    if (id === null) {
      mediaWorkflows.history()
        .then(list => { if (!gone) setRuns(list); })
        .catch(() => { /* ComfyUI is off: a file still works */ });
      return () => { gone = true; };
    }
    void (async () => {
      try {
        const detail = await mediaWorkflows.get(id);
        const shown = detail.draft ?? detail.approved;
        if (gone || !shown) return;
        setVersion(shown);
        setEndpoint(shown.definition.endpoint ?? '');
        setPreparedBy(detail.draft_by ?? null);
        const check = await mediaWorkflows.inspect({
          graph: shown.definition.graph,
          ...(shown.definition.endpoint ? { endpoint: shown.definition.endpoint } : {}),
        });
        if (!gone) setChecked(check);
      } catch (cause) {
        if (!gone) setError(settingsRefusal(cause));
      } finally {
        if (!gone) setBusy(false);
      }
    })();
    return () => { gone = true; };
  }, [id]);

  const guarded = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (cause) {
      setError(cause instanceof SyntaxError ? t('comfyui.workflows.notJson') : settingsRefusal(cause));
    } finally {
      setBusy(false);
    }
  };

  const read = (source: { graph: Record<string, unknown> } | { prompt_id: string }, name = '') => guarded(async () => {
    const address = endpoint.trim();
    const found: InspectedGraph = await mediaWorkflows.inspect({ ...source, ...(address ? { endpoint: address } : {}) });
    setVersion({
      name, description: '', needs: '',
      definition: {
        ...(address ? { endpoint: address } : {}),
        graph: found.graph, inputs: found.inputs, outputs: found.outputs, timeout_secs: 3600,
      },
    });
    setChecked(found);
  });
  const readFile = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    if (!file) return;
    void guarded(async () => {
      const graph = JSON.parse(await file.text()) as Record<string, unknown>;
      await read({ graph }, file.name.replace(/\.json$/i, ''));
    });
  };

  const save = (approve: boolean) => guarded(async () => {
    if (!version) return;
    const { definition } = version;
    const detail = await mediaWorkflows.save({
      ...(id ? { id } : {}),
      name: version.name, description: version.description, needs: version.needs,
      graph: definition.graph, inputs: definition.inputs, outputs: definition.outputs,
      endpoint: endpoint.trim(), timeout_secs: definition.timeout_secs,
    });
    if (approve) await mediaWorkflows.approve(detail.summary.id, detail.digest);
    onSaved();
  });

  const change = (next: Partial<SavedGraph>) => setVersion(now => now && { ...now, ...next });
  const define = (next: Partial<SavedGraph['definition']>) =>
    setVersion(now => now && { ...now, definition: { ...now.definition, ...next } });
  const inputs = version?.definition.inputs ?? [];
  const outputs = version?.definition.outputs ?? [];
  const setInput = (at: number, next: Partial<GraphInput>) => define({ inputs: replaced(inputs, at, next) });
  const setOutput = (at: number, next: Partial<GraphOutput>) => define({ outputs: replaced(outputs, at, next) });
  const graph = (version?.definition.graph ?? {}) as Nodes;
  const free = version ? freeFields(graph, inputs) : [];

  return (
    <Dialog
      open
      onClose={onClose}
      size="lg"
      title={version ? version.name || t('comfyui.workflows.new') : t('comfyui.workflows.add')}
    >
      <div className="set-media-workflow-form" data-testid="media-workflow-dialog">
        {error && <Notice tone="danger">{error}</Notice>}
        {!version && id === null && (
          <>
            <p className="set-hint">{t('comfyui.workflows.importHint')}</p>
            <div>
              <Button icon={<Upload size={13} />} disabled={busy} onClick={() => fileInput.current?.click()}>{t('comfyui.workflows.file')}</Button>
              <input
                ref={fileInput} type="file" hidden accept=".json,application/json"
                aria-label={t('comfyui.workflows.file')} onChange={readFile}
              />
              <p className="set-hint">{t('comfyui.workflows.fileHint')}</p>
            </div>
            {runs.length > 0 && (
              <Field label={t('comfyui.workflows.pastRun')} help={t('comfyui.workflows.pastRunHint')}>
                <Select
                  value=""
                  placeholder={t('comfyui.workflows.choose')}
                  disabled={busy}
                  onChange={run => { if (run) void read({ prompt_id: run }); }}
                  options={runs.map(run => ({
                    value: run.prompt_id,
                    label: [
                      run.at_ms ? new Date(run.at_ms).toLocaleString(locale) : run.prompt_id.slice(0, 8),
                      run.made_by.join(', '),
                    ].filter(Boolean).join(' · '),
                  }))}
                />
              </Field>
            )}
            <Field label={t('comfyui.workflows.pasted')} optional>
              <textarea rows={4} value={pasted} onChange={event => setPasted(event.target.value)} />
            </Field>
            <Field label={t('comfyui.workflows.address')} help={t('comfyui.workflows.addressHint')} optional>
              <input type="url" value={endpoint} onChange={event => setEndpoint(event.target.value)} />
            </Field>
            <div className="set-media-workflow-actions">
              <Button
                variant="primary"
                disabled={busy || !pasted.trim()}
                onClick={() => void guarded(() => read({ graph: JSON.parse(pasted) as Record<string, unknown> }))}
              >
                {t('comfyui.workflows.read')}
              </Button>
            </div>
          </>
        )}

        {version && (
          <>
            {preparedBy && <Notice tone="info">{t('comfyui.workflows.preparedBy', preparedBy)}</Notice>}
            {checked?.unreachable && <Notice tone="warning">{t('comfyui.workflows.unreachable', checked.address)}</Notice>}
            {!!checked?.missing.length && (
              <Notice tone="warning" title={t('comfyui.workflows.missing')}>
                <ul>
                  {checked.missing.map(({ node, class_type, value }) => (
                    <li key={`${node}-${value ?? ''}`}>
                      {value ? t('comfyui.workflows.missingFile', value, class_type) : t('comfyui.workflows.missingNode', class_type)}
                    </li>
                  ))}
                </ul>
              </Notice>
            )}
            <Field label={t('comfyui.workflows.name')} required>
              <input value={version.name} maxLength={80} onChange={event => change({ name: event.target.value })} />
            </Field>
            <Field label={t('comfyui.workflows.description')} help={t('comfyui.workflows.descriptionHint')} optional>
              <textarea rows={2} maxLength={1000} value={version.description} onChange={event => change({ description: event.target.value })} />
            </Field>
            <Field label={t('comfyui.workflows.needs')} help={t('comfyui.workflows.needsHint')} optional>
              <textarea rows={2} maxLength={1000} value={version.needs} onChange={event => change({ needs: event.target.value })} />
            </Field>
            <Field label={t('comfyui.workflows.address')} help={t('comfyui.workflows.addressHint')} optional>
              <input type="url" value={endpoint} onChange={event => setEndpoint(event.target.value)} />
            </Field>
            <Field label={t('comfyui.workflows.timeout')}>
              <input
                type="number" min={1}
                value={Math.round(version.definition.timeout_secs / 60) || ''}
                onChange={event => define({ timeout_secs: Number(event.target.value) * 60 })}
              />
            </Field>

            <fieldset>
              <legend>{t('comfyui.workflows.inputs')}</legend>
              <p className="set-hint">{t('comfyui.workflows.inputsHint')}</p>
              {inputs.map((input, at) => (
                <div key={input.targets.map(target => `${target.node}.${target.field}`).join()} className="set-media-workflow-row">
                  <Field label={t(`comfyui.workflows.kind.${input.kind}`)}>
                    <input value={input.name} pattern="[a-z][a-z0-9_]*" onChange={event => setInput(at, { name: event.target.value })} />
                  </Field>
                  <InputDefault t={t} input={input} onChange={next => define({ inputs: inputs.map((one, index) => (index === at ? next : one)) })} />
                  <IconButton
                    icon={<Trash2 size={13} />}
                    label={t('comfyui.workflows.removeInput', input.name)}
                    onClick={() => define({ inputs: inputs.filter((_, index) => index !== at) })}
                  />
                  <code className="text-xs">
                    {input.targets.map(target => `${graph[target.node]?._meta?.title ?? graph[target.node]?.class_type ?? target.node} · ${target.field}${target.offset ? ` + ${target.offset}` : ''}`).join(', ')}
                  </code>
                </div>
              ))}
              {free.length > 0 && (
                <Select
                  size="sm"
                  value=""
                  aria-label={t('comfyui.workflows.addInput')}
                  placeholder={t('comfyui.workflows.addInput')}
                  onChange={choice => {
                    const field = free[Number(choice)];
                    if (choice && field) define({ inputs: [...inputs, inputFor(field, inputs)] });
                  }}
                  options={free.map((field, index) => ({
                    value: String(index), label: `${field.title} · ${field.field} (${String(field.value).slice(0, 40)})`,
                  }))}
                />
              )}
            </fieldset>

            <fieldset>
              <legend>{t('comfyui.workflows.outputs')}</legend>
              <p className="set-hint">{t('comfyui.workflows.outputsHint')}</p>
              {outputs.map((output, at) => (
                <div key={output.node} className="set-media-workflow-row">
                  <Field label={t('comfyui.workflows.outputName')}>
                    <input value={output.name} pattern="[a-z][a-z0-9_]*" onChange={event => setOutput(at, { name: event.target.value })} />
                  </Field>
                  <Field label={t('comfyui.workflows.outputKind')}>
                    <Select
                      value={output.kind}
                      onChange={kind => setOutput(at, { kind: kind as MediaModality })}
                      options={(['image', 'video', 'file'] as const).map(kind => ({ value: kind, label: t(`comfyui.workflows.made.${kind}`) }))}
                    />
                  </Field>
                  <IconButton
                    icon={<Trash2 size={13} />}
                    label={t('comfyui.workflows.removeInput', output.name)}
                    onClick={() => define({ outputs: outputs.filter((_, index) => index !== at) })}
                  />
                  <Switch
                    label={t('comfyui.workflows.byDefault')}
                    checked={output.default}
                    onChange={next => setOutput(at, { default: next })}
                  />
                </div>
              ))}
            </fieldset>

            <details>
              <summary>{t('comfyui.workflows.graph')}</summary>
              <pre className="text-xs">{JSON.stringify(graph, null, 2)}</pre>
            </details>

            <Notice tone="info">{t('comfyui.workflows.confirmHint', endpoint.trim() || checked?.address || t('comfyui.workflows.usualAddress'))}</Notice>
            <div className="set-media-workflow-actions">
              <Button disabled={busy || !version.name.trim()} onClick={() => void save(false)}>{t('comfyui.workflows.saveDraft')}</Button>
              <Button variant="primary" disabled={busy || !version.name.trim()} onClick={() => void save(true)}>
                {t('comfyui.workflows.confirm')}
              </Button>
            </div>
          </>
        )}
      </div>
    </Dialog>
  );
}

/** What a launch that says nothing runs with; empty makes the input required. */
function InputDefault({ t, input, onChange }: { t: Props['t']; input: GraphInput; onChange: (next: GraphInput) => void }) {
  const set = (value: GraphInput['default'] | undefined) => {
    const next = { ...input };
    delete next.default;
    onChange(value === undefined ? next : { ...next, default: value });
  };
  if (input.kind === 'image' || input.kind === 'seed') {
    return <p className="set-hint">{t(input.kind === 'image' ? 'comfyui.workflows.imageGiven' : 'comfyui.workflows.seedDrawn')}</p>;
  }
  const label = t('comfyui.workflows.default');
  const text = input.default === undefined ? '' : String(input.default);
  if (input.kind === 'boolean' || input.choices?.length) {
    const choices = input.kind === 'boolean' ? ['true', 'false'] : input.choices ?? [];
    return (
      <Field label={label}>
        <Select
          value={text}
          placeholder={t('comfyui.workflows.required')}
          onChange={value => set(value === '' ? undefined : input.kind === 'boolean' ? value === 'true' : value)}
          options={choices.map(value => ({ value, label: input.kind === 'boolean' ? t(`comfyui.workflows.${value}`) : value }))}
        />
      </Field>
    );
  }
  const numeric = input.kind === 'integer' || input.kind === 'number';
  return (
    <Field label={label}>
      <input
        type={numeric ? 'number' : 'text'}
        step={input.kind === 'number' ? 'any' : 1}
        value={text}
        placeholder={t('comfyui.workflows.required')}
        onChange={event => {
          const { value } = event.target;
          set(value === '' ? undefined : numeric ? Number(value) : value);
        }}
      />
    </Field>
  );
}
