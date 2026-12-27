// Mirror of ApiCallAiHelper, scoped to the "Custom API plugin" creation
// form in McpPage. Shares the same UX shell (single-phase chat, header
// agent dropdown, top context chip, welcome state with starter chips)
// and the same KRONN:APPLY block protocol — but the system prompt
// targets Custom API spec extraction instead of ApiCall step editing,
// and Apply suggestions land in form state instead of a workflow step.
//
// TD-helpers-unify: ApiCallAiHelper and CustomApiAiHelper share ~60% of
// their lifecycle code (phases, streaming, agent dropdown, welcome
// state). The KRONN:APPLY parser is already shared. A future refactor should extract a
// shared `<AiChatHelperShell>` that both consume via injected
// buildSystemPrompt / buildContext / onApply slots.

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Bot, X, Send, Sparkles, Loader2, Minus, Maximize2,
  ClipboardPaste, Link2, MessageSquareText, AlertTriangle,
} from 'lucide-react';
import { assistantConversations, discussions as discussionsApi } from '../lib/api';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import { isLocaleLoaded, loadLocale, t as translate, type UILocale } from '../lib/i18n';
import type { AgentType, AssistantConversation, CustomApiPayload } from '../types/generated';
import { sanitizeForAssistant, scrubSecrets } from '../lib/assistantSecrets';
import { AssistantConversationList } from './AssistantConversationList';
import { AssistantAgentPicker } from './AssistantAgentPicker';
import {
  assistantChoiceFromDiscussion, assistantDiscussionTarget, sameAssistantChoice, type AssistantAgentChoice,
} from '../lib/assistantAgentChoice';
import {
  notifyAssistantConversationsChanged,
  pendingFor,
  recordApplied,
  settlePending,
  recordProposal,
  transcriptToChat,
} from './assistantConversation';
import { parseKronnApply } from '../lib/kronnApply';
import { launchRefusal } from '../lib/agentLaunch';
import { KronnApplyNotice } from './KronnApplyNotice';
import {
  applyToCustomForm,
  buildContextBlock,
  buildSystemPrompt,
  customApiSecrets,
  descriptionWasMasked,
  maskedProposalFields,
  type CustomApiFormSnapshot,
  type Translator,
} from './customApiAiHelperUtils';
import './aiHelper.css';
import { useT } from '../lib/I18nContext';

function toUILocale(lang: string | undefined): UILocale {
  if (lang === 'fr' || lang === 'en' || lang === 'es' || lang === 'zh') return lang;
  return 'en';
}

/** Snapshot of the in-progress form passed to the helper, plus the apply
 *  callback that lets the helper push the agent's suggestions back into
 *  the parent form state. Shape mirrors `CustomApiPayload`. */
export interface CustomApiAiHelperProps {
  /** Current form values — rendered into the context block so the agent
   *  sees what the user has typed so far and only fills the gaps. */
  formSnapshot: CustomApiFormSnapshot;
  /** Apply a partial Custom API spec back to the parent form state. */
  onApply: (updates: Partial<CustomApiPayload>) => void;
  /** Agents installed locally — used to pre-select & populate the picker. */
  installedAgents: AgentType[];
  /** Backend output-language (Settings → Output language) drives the
   *  agent's reply language. UI labels stay UI-locale. */
  configLanguage?: string;
  /** Server id of the plugin being edited; null while it is being created. */
  targetId?: string | null;
  /** Called with each conversation started, so the form can attach it to the
   *  plugin once created. */
  onConversationStarted?: (discussionId: string) => void;
  t: Translator;
}

type Phase = 'closed' | 'chatting';

interface ChatMessage {
  role: 'user' | 'assistant';
  text: string;
  /** KT-2343 — the server placed this turn's description masked. */
  descriptionMasked?: boolean;
}

export function CustomApiAiHelper({
  formSnapshot,
  onApply,
  installedAgents,
  configLanguage,
  targetId = null,
  onConversationStarted,
  t,
}: CustomApiAiHelperProps) {
  const { tp } = useT();
  const agentLocale = toUILocale(configLanguage);
  const agentT = useCallback<Translator>(
    (key, ...args) => translate(agentLocale, key, ...args),
    [agentLocale],
  );

  const [phase, setPhase] = useState<Phase>('closed');
  const [activeAgent, setActiveAgent] = useState<AssistantAgentChoice | null>(null);
  const [discussionId, setDiscussionId] = useState<string | null>(null);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [streaming, setStreaming] = useState(false);
  const streamingRef = useRef(false);
  const [input, setInput] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [minimized, setMinimized] = useState(false);
  const [appliedSignatures, setAppliedSignatures] = useState<Set<string>>(new Set());
  // KT-2343 — once the assistant received the description masked, no proposed
  // description is applied in this conversation.
  const [descriptionMasked, setDescriptionMasked] = useState(false);
  const abortRef = useRef<AbortController | null>(null);
  // Each open/resume/switch/close starts a new session: a late response of an
  // older one (a slow GET, a create, a stream chunk) is dropped.
  const sessionRef = useRef(0);
  const [loading, setLoading] = useState(false);
  const loadingRef = useRef(false);
  const formSecrets = customApiSecrets(formSnapshot);
  const messagesEndRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (phase !== 'chatting' || minimized) return undefined;
    const id = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(id);
  }, [phase, minimized, streaming]);

  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: 'auto', block: 'end' });
  }, [messages]);

  // The conversation is kept (KT-1111): unmounting only stops the stream.
  useEffect(() => () => abortRef.current?.abort(), []);

  const beginSession = useCallback(() => {
    abortRef.current?.abort();
    streamingRef.current = false;
    loadingRef.current = false;
    setLoading(false);
    sessionRef.current += 1;
    return sessionRef.current;
  }, []);

  const close = useCallback(() => {
    beginSession();
    if (discussionId) notifyAssistantConversationsChanged();
    setDiscussionId(null);
    setMessages([]);
    setInput('');
    setError(null);
    setAppliedSignatures(new Set());
    setDescriptionMasked(false);
    setStreaming(false);
    setMinimized(false);
    setActiveAgent(null);
    setPhase('closed');
  }, [discussionId, beginSession]);

  const resume = useCallback(async (conversation: AssistantConversation) => {
    const session = beginSession();
    // Nothing can be sent until the history is loaded, so it cannot be lost.
    loadingRef.current = true;
    setLoading(true);
    setStreaming(false);
    setPhase('chatting');
    setMinimized(false);
    setActiveAgent({ agent: conversation.agent, tier: null });
    setDiscussionId(conversation.discussion_id);
    setMessages([]);
    setInput('');
    setError(null);
    setAppliedSignatures(new Set(conversation.last_applied_signature ? [conversation.last_applied_signature] : []));
    setDescriptionMasked(false);
    try {
      if (!isLocaleLoaded(agentLocale)) await loadLocale(agentLocale);
      const disc = await discussionsApi.get(conversation.discussion_id);
      if (session !== sessionRef.current) return;
      // KT-1885 — the picker shows what the conversation runs on: its connection and its tier.
      setActiveAgent(assistantChoiceFromDiscussion(conversation.agent, disc));
      const chat = transcriptToChat(disc.messages, [
        agentT('mcp.custom.helper.sys.userQuestion'),
        t('mcp.custom.helper.sys.userQuestion'),
      ]);
      // The user turns, in the order `transcriptToChat` keeps them.
      const maskedTurns = disc.messages
        .filter((message, index) => message.channel !== 'note' && message.role === 'User' && index > 0)
        .map(message => descriptionWasMasked(message.content));
      let turn = 0;
      setMessages(chat.map(msg => (msg.role === 'user' ? { ...msg, descriptionMasked: maskedTurns[turn++] ?? false } : msg)));
      setDescriptionMasked(maskedTurns.some(Boolean));
      // An unattached conversation joins this plugin, or the draft being created.
      if (!conversation.target_id) {
        if (targetId) {
          assistantConversations.update(conversation.discussion_id, { target_id: targetId })
            .then(() => {
              settlePending(targetId, conversation.discussion_id);
              notifyAssistantConversationsChanged();
            })
            .catch(e => console.warn('[CustomApiAiHelper] attach on resume failed:', e));
        } else {
          onConversationStarted?.(conversation.discussion_id);
        }
      }
    } catch (e) {
      if (session !== sessionRef.current) return;
      console.error('[CustomApiAiHelper] resume failed:', e);
      setError(String(e));
    } finally {
      if (session === sessionRef.current) {
        loadingRef.current = false;
        setLoading(false);
      }
    }
  }, [agentLocale, agentT, t, beginSession, targetId, onConversationStarted]);

  const startWithAgentRef = useRef<((agent: AssistantAgentChoice) => Promise<void>) | null>(null);

  const switchAgent = useCallback((agent: AssistantAgentChoice) => {
    if (sameAssistantChoice(activeAgent, agent) || streaming) return;
    // The previous conversation stays kept; the new agent starts a fresh one.
    setDiscussionId(null);
    setMessages([]);
    setInput('');
    setError(null);
    setAppliedSignatures(new Set());
    setDescriptionMasked(false);
    void startWithAgentRef.current?.(agent);
  }, [activeAgent, streaming]);

  const startWithAgent = useCallback(async (agent: AssistantAgentChoice) => {
    const session = beginSession();
    setPhase('chatting');
    setActiveAgent(agent);
    setMessages([]);
    setError(null);
    setDescriptionMasked(false);
    try {
      if (!isLocaleLoaded(agentLocale)) await loadLocale(agentLocale);
      const label = formSnapshot.name.trim();
      // One server call creates and files the conversation; the server masks
      // the form's secrets before the first insert.
      const disc = await discussionsApi.create({
        project_id: null,
        title: `🤖 ${t('mcp.custom.helper.discTitle')}${label ? ` · ${label}` : ''}`,
        // KT-1885 — the agent or connection chosen in the shared picker, at its tier.
        ...assistantDiscussionTarget(agent),
        language: configLanguage ?? 'fr',
        initial_prompt: buildSystemPrompt(agentT),
        assistant: {
          kind: 'custom_api',
          target_id: targetId,
          target_label: label,
          secrets: formSecrets,
        },
      });
      notifyAssistantConversationsChanged();
      onConversationStarted?.(disc.id);
      if (session !== sessionRef.current) return;
      setDiscussionId(disc.id);
    } catch (e) {
      if (session !== sessionRef.current) return;
      console.error('[CustomApiAiHelper] startWithAgent failed:', e);
      setError(launchRefusal(t, e) ?? (isLocalizedRefusal(e) ? localizedRefusal(e, t) : String(e)));
    }
  }, [t, configLanguage, agentLocale, agentT, formSnapshot.name, targetId, onConversationStarted, beginSession, formSecrets]);

  useEffect(() => {
    startWithAgentRef.current = startWithAgent;
  }, [startWithAgent]);

  const sendMessage = useCallback(async (overrideText?: string) => {
    const typed = (overrideText ?? input).trim();
    if (!typed || !discussionId || streamingRef.current || loadingRef.current) return;
    const session = sessionRef.current;
    // The conversation is kept: no secret typed in the form may enter it.
    const secrets = formSecrets;
    const userText = sanitizeForAssistant(typed, secrets);
    streamingRef.current = true;
    setInput('');
    setError(null);
    setMessages(prev => [...prev, { role: 'user', text: userText }, { role: 'assistant', text: '' }]);
    setStreaming(true);

    try {
      if (!isLocaleLoaded(agentLocale)) await loadLocale(agentLocale);
    } catch (e) {
      if (session !== sessionRef.current) return;
      setMessages(prev => prev.slice(0, -2));
      setInput(userText);
      setError(String(e));
      streamingRef.current = false;
      setStreaming(false);
      return;
    }
    const contextBlock = buildContextBlock(formSnapshot, agentT);
    const enriched = sanitizeForAssistant(
      `${contextBlock}\n\n${agentT('mcp.custom.helper.sys.userQuestion')}\n${userText}`,
      secrets,
    );

    const controller = new AbortController();
    abortRef.current = controller;
    let reply = '';

    await discussionsApi.sendMessageStream(
      discussionId,
      // The description is sent as typed: the server masks it and says so.
      { content: enriched, assistant_secrets: secrets, assistant_description: formSnapshot.description },
      chunk => {
        if (session !== sessionRef.current) return;
        reply += chunk;
        setMessages(prev => {
          const last = prev[prev.length - 1];
          if (last?.role !== 'assistant') {
            return [...prev, { role: 'assistant', text: chunk }];
          }
          return [...prev.slice(0, -1), { ...last, text: last.text + chunk }];
        });
      },
      () => {
        recordProposal(discussionId, reply);
        if (session !== sessionRef.current) return;
        streamingRef.current = false;
        setStreaming(false);
      },
      err => {
        if (session !== sessionRef.current) return;
        console.error('[CustomApiAiHelper] sendMessageStream error:', err);
        setError(err);
        streamingRef.current = false;
        setStreaming(false);
      },
      controller.signal,
      undefined,
      undefined,
      receipt => {
        if (session !== sessionRef.current || !receipt.description_masked) return;
        setDescriptionMasked(true);
        setMessages(prev => {
          const at = prev.map(msg => msg.role).lastIndexOf('user');
          if (at < 0) return prev;
          return prev.map((msg, index) => (index === at ? { ...msg, descriptionMasked: true } : msg));
        });
      },
    );
  }, [input, discussionId, formSnapshot, formSecrets, agentLocale, agentT]);

  const stopStream = useCallback(() => {
    abortRef.current?.abort();
    if (discussionId) {
      discussionsApi.stop(discussionId).catch(() => { /* the helper is closing, nobody waits for the stop */ });
    }
    streamingRef.current = false;
    setStreaming(false);
  }, [discussionId]);

  const handleApply = useCallback((sig: string, parsed: Record<string, unknown>) => {
    onApply(applyToCustomForm(parsed, descriptionMasked));
    if (discussionId) recordApplied(discussionId, sig);
    setAppliedSignatures(prev => {
      const next = new Set(prev);
      next.add(sig);
      return next;
    });
  }, [onApply, discussionId, descriptionMasked]);

  const conversationList = (
    <AssistantConversationList
      filter={targetId
        // Also the conversations this browser still owes it (failed attach).
        ? { kind: 'custom_api', target_id: targetId, include_unattached: true, pending_ids: pendingFor(targetId) }
        : { kind: 'custom_api', unattached: true }}
      activeDiscussionId={discussionId}
      onResume={resume}
      t={t}
    />
  );

  // ─── Phase: closed ────────────────────────────────────────────────────
  if (phase === 'closed') {
    return (
      <>
        <button
          type="button"
          className="wf-apicall-ai-trigger"
          onClick={() => {
            if (installedAgents.length === 0) {
              setError(t('mcp.custom.helper.noAgents'));
              return;
            }
            void startWithAgent({ agent: installedAgents[0], tier: null });
          }}
          title={t('mcp.custom.helper.triggerHint')}
        >
          <Sparkles size={11} /> {t('mcp.custom.helper.trigger')}
        </button>
        {conversationList}
        {error && (
          <span className="wf-apicall-ai-inline-error" role="alert">
            {error}
          </span>
        )}
      </>
    );
  }

  // ─── Phase: chatting ──────────────────────────────────────────────────
  return (
    <>
      <button
        type="button"
        className="wf-apicall-ai-trigger wf-apicall-ai-trigger-active"
        onClick={() => setMinimized(m => !m)}
      >
        <Sparkles size={11} /> {t('mcp.custom.helper.trigger')}
      </button>
      {conversationList}
      {!minimized && (
        <div className="wf-apicall-ai-bubble" role="dialog" aria-label={t('mcp.custom.helper.bubbleTitle')}>
          <div className="wf-apicall-ai-bubble-header">
            <Bot size={13} />
            {/* KT-1885 — the shared agent picker: installed agents, external
                connections and tiers. */}
            <div className="wf-apicall-ai-agent-selector">
              {activeAgent ? (
                <AssistantAgentPicker
                  installedAgents={installedAgents}
                  current={activeAgent}
                  onSelect={switchAgent}
                  disabled={streaming || loading}
                  title={t('mcp.custom.helper.switchAgent')}
                  t={t}
                />
              ) : <span>{t('mcp.custom.helper.bubbleTitle')}</span>}
            </div>
            <span className="wf-apicall-ai-bubble-eph" title={t('aiHelper.keptHint')}>{t('aiHelper.kept')}</span>
            <button
              type="button"
              className="wf-apicall-ai-icon-btn"
              onClick={() => setMinimized(true)}
              title={t('mcp.custom.helper.minimize')}
              aria-label={t('mcp.custom.helper.minimize')}
            >
              <Minus size={12} />
            </button>
            <button
              type="button"
              className="wf-apicall-ai-icon-btn"
              onClick={close}
              title={t('mcp.custom.helper.close')}
              aria-label={t('mcp.custom.helper.close')}
            >
              <X size={12} />
            </button>
          </div>

          <div className="wf-apicall-ai-context-chip wf-apicall-ai-context-chip-top" title={t('mcp.custom.helper.contextHint')}>
            <span>📎</span>
            <span className="wf-apicall-ai-context-chip-label">
              {formSnapshot.name || t('mcp.custom.helper.ctx.unnamed')}
              {formSnapshot.base_url ? ` · ${formSnapshot.base_url}` : ''}
              {formSnapshot.fields.filter(f => f.label.trim()).length > 0
                ? ` · ${tp('mcp.custom.helper.ctx.fieldsCount', formSnapshot.fields.filter(f => f.label.trim()).length)}`
                : ''}
            </span>
          </div>

          <div className="wf-apicall-ai-bubble-messages">
            {messages.length === 0 && !streaming && (
              <div className="wf-apicall-ai-welcome">
                <div className="wf-apicall-ai-welcome-title">
                  {t('mcp.custom.helper.welcome')}
                </div>
                <div className="wf-apicall-ai-welcome-chips">
                  <button
                    type="button"
                    className="wf-apicall-ai-starter-chip"
                    onClick={() => {
                      setInput(t('mcp.custom.helper.starter.curlPrompt'));
                      inputRef.current?.focus();
                    }}
                  >
                    <ClipboardPaste size={11} /> {t('mcp.custom.helper.starter.curl')}
                  </button>
                  <button
                    type="button"
                    className="wf-apicall-ai-starter-chip"
                    onClick={() => {
                      setInput(t('mcp.custom.helper.starter.docsPrompt'));
                      inputRef.current?.focus();
                    }}
                  >
                    <Link2 size={11} /> {t('mcp.custom.helper.starter.docs')}
                  </button>
                  <button
                    type="button"
                    className="wf-apicall-ai-starter-chip"
                    onClick={() => {
                      setInput(t('mcp.custom.helper.starter.describePrompt'));
                      inputRef.current?.focus();
                    }}
                  >
                    <MessageSquareText size={11} /> {t('mcp.custom.helper.starter.describe')}
                  </button>
                </div>
              </div>
            )}
            {messages.map((msg, idx) => (
              <ChatMessageView
                key={idx}
                msg={msg}
                streaming={streaming && idx === messages.length - 1}
                appliedSignatures={appliedSignatures}
                onApply={handleApply}
                onRetry={() => void sendMessage(t('aiHelper.apply.retryPrompt'))}
                retryDisabled={streaming || loading || !discussionId}
                secrets={formSecrets}
                descriptionMasked={descriptionMasked}
                t={t}
              />
            ))}
            {streaming && messages[messages.length - 1]?.text === '' && (
              <div className="wf-apicall-ai-typing">
                <Loader2 size={11} className="spin" /> {t('mcp.custom.helper.thinking')}
              </div>
            )}
            <div ref={messagesEndRef} />
          </div>

          {error && (
            <div className="wf-apicall-ai-error" role="alert">
              {error}
            </div>
          )}

          <div className="wf-apicall-ai-bubble-input">
            <textarea
              aria-label={t('mcp.custom.helper.inputPlaceholder')}
              ref={inputRef}
              value={input}
              onChange={e => setInput(e.target.value)}
              onKeyDown={e => {
                if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  void sendMessage();
                }
              }}
              placeholder={t('mcp.custom.helper.inputPlaceholder')}
              rows={2}
              disabled={streaming || loading}
              aria-busy={loading}
              autoFocus
            />
            {streaming ? (
              <button
                type="button"
                className="wf-apicall-ai-send-btn wf-apicall-ai-stop-btn"
                onClick={stopStream}
                title={t('mcp.custom.helper.stop')}
                aria-label={t('mcp.custom.helper.stop')}
              >
                <Loader2 size={11} className="spin" />
              </button>
            ) : (
              <button
                type="button"
                className="wf-apicall-ai-send-btn"
                onClick={() => void sendMessage()}
                disabled={!input.trim() || !discussionId || loading}
                title={t('mcp.custom.helper.send')}
                aria-label={t('mcp.custom.helper.send')}
              >
                <Send size={11} />
              </button>
            )}
          </div>
        </div>
      )}
      {minimized && (
        <button
          type="button"
          className="wf-apicall-ai-restore"
          onClick={() => setMinimized(false)}
          title={t('mcp.custom.helper.restore')}
          aria-label={t('mcp.custom.helper.restore')}
        >
          <Maximize2 size={11} />
        </button>
      )}
    </>
  );
}

// ─── Sub-components (mirrored from ApiCallAiHelper, kept local to avoid
// a fragile cross-component dependency). The KRONN:APPLY parser is shared
// through lib/kronnApply. ────────────────────────────────────────────────

interface ChatMessageViewProps {
  msg: ChatMessage;
  /** True while this message is still being streamed: a partial block is not yet an error. */
  streaming: boolean;
  appliedSignatures: Set<string>;
  onApply: (sig: string, parsed: Record<string, unknown>) => void;
  onRetry: () => void;
  retryDisabled: boolean;
  /** Form values masked from what is displayed, replies and resumed history included. */
  secrets: string[];
  /** The assistant received the description masked in this conversation. */
  descriptionMasked: boolean;
  t: Translator;
}

function ChatMessageView({
  msg, streaming, appliedSignatures, onApply, onRetry, retryDisabled, secrets, descriptionMasked, t,
}: ChatMessageViewProps) {
  const { blocks, prose, unreadable } = msg.role === 'assistant'
    ? parseKronnApply(msg.text)
    : { blocks: [], prose: msg.text, unreadable: null };

  return (
    <div className={`wf-apicall-ai-msg wf-apicall-ai-msg-${msg.role}`}>
      {prose && <div className="wf-apicall-ai-msg-text">{scrubSecrets(prose, secrets)}</div>}
      {msg.descriptionMasked && (
        <div className="wf-apicall-ai-description-masked" role="note">
          <AlertTriangle size={11} aria-hidden="true" />
          <span>{t('mcp.custom.helper.descriptionMasked')}</span>
        </div>
      )}
      {blocks.map(block => (
        <SuggestionCard
          key={block.signature}
          parsed={block.parsed}
          applied={appliedSignatures.has(block.signature)}
          onApply={() => onApply(block.signature, block.parsed)}
          secrets={secrets}
          descriptionMasked={descriptionMasked}
          t={t}
        />
      ))}
      {unreadable !== null && !streaming && (
        <KronnApplyNotice raw={unreadable} onRetry={onRetry} retryDisabled={retryDisabled} t={t} />
      )}
    </div>
  );
}

interface SuggestionCardProps {
  parsed: Record<string, unknown>;
  applied: boolean;
  onApply: () => void;
  secrets: string[];
  descriptionMasked: boolean;
  t: Translator;
}

function SuggestionCard({ parsed, applied, onApply, secrets, descriptionMasked, t }: SuggestionCardProps) {
  const fields = Object.entries(parsed).filter(([, v]) => v !== undefined && v !== null);
  // KT-2343 — the fields Apply leaves as they were: marked before, explained after.
  const skipped = maskedProposalFields(parsed, descriptionMasked);
  const masked = applied ? skipped : [];
  return (
    <div className={`wf-apicall-ai-suggestion${applied ? ' wf-apicall-ai-suggestion-applied' : ''}`}>
      <div className="wf-apicall-ai-suggestion-header">
        <Sparkles size={11} />
        <span>{t('mcp.custom.helper.suggestion')}</span>
      </div>
      <ul className="wf-apicall-ai-suggestion-list">
        {fields.map(([k, v]) => (
          <li key={k}>
            <strong>{k}</strong>: <code>{scrubSecrets(typeof v === 'string' ? v : JSON.stringify(v), secrets)}</code>
            {skipped.includes(k) && (
              <span className="wf-apicall-ai-suggestion-skip">{t('mcp.custom.helper.willNotApply')}</span>
            )}
          </li>
        ))}
      </ul>
      <button
        type="button"
        className="wf-apicall-ai-apply-btn"
        onClick={onApply}
        disabled={applied}
      >
        {applied ? t('mcp.custom.helper.applied') : t('mcp.custom.helper.apply')}
      </button>
      {masked.length > 0 && (
        <div className="wf-apicall-ai-suggestion-masked" role="status">
          {masked.map(key => (
            <div key={key} className="wf-apicall-ai-suggestion-masked-line">
              <AlertTriangle size={11} aria-hidden="true" />
              <span>
                {key === 'description' && descriptionMasked
                  ? t('mcp.custom.helper.descriptionMaskedNotApplied')
                  : t('mcp.custom.helper.maskedNotApplied', key)}
              </span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
