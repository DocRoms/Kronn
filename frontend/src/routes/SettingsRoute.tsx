import { useEffect, useState } from 'react';
import { Navigate, useLocation, useParams } from 'react-router';
import { EXTERNAL_CONTENT_SECTION_ID, type EmbedOriginPrefill } from '../components/settings/ExternalContentSection';
import { useKronnNavigate } from '../hooks/useKronnNavigate';
import { useDashboardContext } from '../lib/dashboardContext';
import { embedSettingsOrigin } from '../lib/live-page-navigation';
import {
  DEFAULT_SETTINGS_SUB_PAGE,
  EMBED_SETTINGS_PATH,
  anchorOfHash,
  designSystemPath,
  legacyDesignSystemLocation,
  legacyInstructionTab,
  settingsRedirectPath,
  settingsSectionOf,
  settingsSubPageFromSegment,
  type SettingsIntent,
} from '../lib/routes';
import { revealWhenSettled } from '../lib/revealWhenSettled';
import { instructionsPath } from '../lib/agentInstructions';
import { SettingsPage } from '../pages/SettingsPage';
import { useLocationIntent } from './useLocationIntent';

export function SettingsRoute() {
  const ctx = useDashboardContext();
  const nav = useKronnNavigate();
  const { settingsSubPage } = useParams();
  // A model error points at one agent's tier: a one-shot arrival intent.
  const [intent, consumeIntent] = useLocationIntent<SettingsIntent>();
  // A blocked embed links to the allowed-sites section with its site typed in
  // (`/config/artifacts?origin=…`), from this tab or from a standalone Page.
  // The address is an arrival: it types its site in once, then gives way to
  // the section's own address (`/config/work#settings-artifacts`), so neither
  // a reload nor a Back replays it. Each arrival bumps the nonce, so asking
  // again for the same site refocuses it. Arrivals are told apart by stepping
  // onto the address, not by its history key: an entry pushed from outside
  // the router carries none.
  const location = useLocation();
  const onEmbedSettings = location.pathname.replace(/\/+$/, '') === EMBED_SETTINGS_PATH;
  const [embedOriginPrefill, setEmbedOriginPrefill] = useState<EmbedOriginPrefill | null>(null);
  const [embedArrivalTaken, setEmbedArrivalTaken] = useState(false);
  if (onEmbedSettings !== embedArrivalTaken) {
    setEmbedArrivalTaken(onEmbedSettings);
    if (onEmbedSettings) {
      setEmbedOriginPrefill(previous => ({ origin: embedSettingsOrigin(location.search), nonce: (previous?.nonce ?? 0) + 1 }));
    }
  }
  useEffect(() => {
    if (onEmbedSettings) nav.toSettingsSection(EXTERNAL_CONTENT_SECTION_ID, {}, { replace: true });
  }, [onEmbedSettings, nav]);
  // `/config/<sub-page>#<anchor>`: each arrival brings the anchor (a section,
  // or a field such as `#run-payload-retention`) into view once the page has
  // settled, so the sections still loading above it do not push it away. Not
  // the address the page's own link has just set: the page has already
  // scrolled there. That is said for that one move only, and kept in memory,
  // never in the history entry: a reload, Back and Forward to the entry are arrivals.
  const { hash, key: arrival } = location;
  const [inPageMove, setInPageMove] = useState<{ anchor: string; key: string | null } | null>(null);
  if (inPageMove) {
    if (inPageMove.key === null && hash === `#${encodeURIComponent(inPageMove.anchor)}`) {
      setInPageMove({ ...inPageMove, key: arrival });
    } else if (inPageMove.key !== null && inPageMove.key !== arrival) {
      setInPageMove(null);
    }
  }
  const scrolledByPage = inPageMove !== null && (inPageMove.key === null || inPageMove.key === arrival);
  const hashAnchor = anchorOfHash(hash);
  // KT-1987 — the design system left this page for its own sub-page: its old
  // address (`#design-system`) and the anchors of its entries land there, on
  // the tab and the entry they name.
  const designSystem = legacyDesignSystemLocation(hashAnchor);
  // KT-1924 — skills, profiles and directives are managed in Automation ›
  // « Consignes des agents »: their old anchors land on the tab they name.
  const instructionTab = legacyInstructionTab(hashAnchor);
  const redirect = designSystem || instructionTab || onEmbedSettings ? null : settingsRedirectPath(location.pathname, hash, settingsSubPage);
  const arrivalAnchor = scrolledByPage || designSystem || instructionTab || redirect ? null : hashAnchor;
  useEffect(() => {
    if (!arrivalAnchor) return undefined;
    return revealWhenSettled(arrivalAnchor);
  }, [arrivalAnchor, arrival]);
  if (designSystem) return <Navigate to={designSystemPath(designSystem)} replace />;
  if (instructionTab) return <Navigate to={instructionsPath(instructionTab)} replace />;
  if (redirect) return <Navigate to={redirect} replace state={location.state} />;
  const subPage = onEmbedSettings
    ? settingsSectionOf(EXTERNAL_CONTENT_SECTION_ID)?.page ?? DEFAULT_SETTINGS_SUB_PAGE
    : settingsSubPageFromSegment(settingsSubPage) ?? DEFAULT_SETTINGS_SUB_PAGE;
  return (
    <SettingsPage
      agents={ctx.agents}
      agentAccess={ctx.agentAccess}
      configLanguage={ctx.configLanguage}
      projects={ctx.projects}
      refetchAgents={ctx.refetchAgents}
      refetchAgentAccess={ctx.refetchAgentAccess}
      refetchLanguage={ctx.refetchLanguage}
      refetchProjects={ctx.refetchProjects}
      refetchDiscussions={ctx.refetchDiscussions}
      onReset={ctx.onReset}
      onNavigateDiscussion={nav.toDiscussion}
      subPage={subPage}
      // Another sub-page, or an anchor of another one: a step Back can undo.
      onOpenSubPage={page => nav.toSettingsSubPage(page)}
      onOpenAnchor={anchor => nav.toSettingsSection(anchor)}
      // A link to one of the sub-page's own anchors moves the address in
      // place: a step inside one page is not a step Back has to walk through.
      onAnchorFollowed={anchorId => {
        setInPageMove({ anchor: anchorId, key: null });
        nav.toSettingsSection(anchorId, {}, { replace: true });
      }}
      onOpenDesignSystem={() => nav.toDesignSystem()}
      onOpenInstructions={kind => nav.toInstructions(kind)}
      arrivalAnchor={arrivalAnchor}
      arrivalToken={arrival}
      toast={ctx.toast}
      embedOriginPrefill={embedOriginPrefill}
      modelTierTarget={intent?.modelTier ?? null}
      onModelTierTargetConsumed={consumeIntent}
      // The API audit section only shows once at least one API plugin
      // (registry or custom) has a config in this Kronn instance.
      hasConfiguredApi={ctx.mcpOverview.configs.some(cfg =>
        ctx.mcpOverview.servers.some(s => s.id === cfg.server_id && s.api_spec != null)
      )}
    />
  );
}
