import { describe, expect, it } from 'vitest';
import { labelNamesAnotherModel, relabelForAgent } from '../shadowNaming';

describe('a shadow label that names another model (KT-2289)', () => {
  const ran = { agent: 'Ollama', model: 'qwen4:35b-a3b-nvfp4' };

  it('flags a model or a provider the shadow does not run', () => {
    expect(labelNamesAnotherModel('qwen3.8:27b-mlx', ran)).toBe(true);
    expect(labelNamesAnotherModel('Qwen 3.8 local', ran)).toBe(true);
    expect(labelNamesAnotherModel('Revue via LiteLLM', ran)).toBe(true);
    expect(labelNamesAnotherModel('gpt-6 baseline', { agent: 'Codex', model: 'gpt-5.5' })).toBe(true);
  });

  it('flags the four labels of run 9382c3d0, none of which named what ran', () => {
    expect(labelNamesAnotherModel('Qwen 3.8 27B (local)', { agent: 'Ollama', model: 'qwen4:35b-a3b-nvfp4' })).toBe(true);
    expect(labelNamesAnotherModel('GLM 5.3 (OpenRouter)', { agent: 'Ollama', model: 'qwen3.8:27b-mlx' })).toBe(true);
    expect(labelNamesAnotherModel('GPT-5.1 (LiteLLM)', { agent: 'OpenCode', model: 'opencode-go/kimi-k3.1-pro' })).toBe(true);
    expect(labelNamesAnotherModel('DeepSeek v4.1 flash (NVIDIA)', { agent: 'Nvidia', model: 'z-ai/glm-5.3-flash' })).toBe(true);
  });

  it('accepts a label that agrees with what runs, or names no model', () => {
    expect(labelNamesAnotherModel('qwen4', ran)).toBe(false);
    expect(labelNamesAnotherModel('Qwen 4 rapide (Ollama)', ran)).toBe(false);
    expect(labelNamesAnotherModel('Claude Opus 5.5', { agent: 'ClaudeCode', model: 'claude-opus-5-5' })).toBe(false);
    expect(labelNamesAnotherModel('Revue rapide, température 0.7', ran)).toBe(false);
    expect(labelNamesAnotherModel('', ran)).toBe(false);
    // A model nothing resolved is never contradicted.
    expect(labelNamesAnotherModel('qwen3.8', { agent: 'Ollama' })).toBe(false);
  });
});

describe('a generated label follows a model change (KT-2289)', () => {
  const nameOf = (agent?: { agent: string; model?: string }) => (agent ? `${agent.agent} · ${agent.model ?? 'default'}` : 'Ollama · main');
  const old = { agent: 'Ollama' as const, model: 'qwen3.8:27b-mlx' };
  const next = { agent: 'Ollama' as const, model: 'qwen4:35b-a3b-nvfp4' };

  it('rewrites a label that was the old model, the old `Agent · model` or the old agent', () => {
    expect(relabelForAgent('qwen3.8:27b-mlx', old, next, nameOf)).toBe('qwen4:35b-a3b-nvfp4');
    expect(relabelForAgent('Ollama · qwen3.8:27b-mlx', old, next, nameOf)).toBe('Ollama · qwen4:35b-a3b-nvfp4');
    expect(relabelForAgent('Ollama', old, { agent: 'LiteLlm', model: 'glm-5.2' }, nameOf)).toBe('LiteLLM');
    expect(relabelForAgent('Ollama · main', undefined, next, nameOf)).toBe('Ollama · qwen4:35b-a3b-nvfp4');
  });

  it('keeps a label the human wrote, and an empty one', () => {
    expect(relabelForAgent('Revue rapide', old, next, nameOf)).toBe('Revue rapide');
    expect(relabelForAgent('', old, next, nameOf)).toBe('');
  });
});
