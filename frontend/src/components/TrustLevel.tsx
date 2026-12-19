// KT-1492 — the Settings sections of the trust levels and the link that reaches
// them. Setting a level, and its raise confirmation, live in AccessLevel.tsx.
import type { ComponentProps } from 'react';
import { settingsSectionPath } from '../lib/routes';
import { AppLink } from './AppLink';
import './TrustLevel.css';

/** The Settings section that holds the global level (Settings › Security › Default access). */
export const TRUST_SETTINGS_SECTION = 'settings-trust';
/** The Settings section that enrols the authenticator (Settings › Authenticator). */
export const TRUST_PROOF_SECTION = 'settings-authenticator';

/** A link to a Settings section: scrolls to it when it is on this page,
 *  otherwise opens Configuration there. */
export function TrustSectionLink({
  section, onFollow, children, className, ...rest
}: { section: string; onFollow?: () => void } & Omit<ComponentProps<typeof AppLink>, 'to' | 'onNavigate'>) {
  const to = settingsSectionPath(section);
  const follow = () => {
    const target = document.getElementById(section);
    if (!target) { window.location.assign(to); return; }
    onFollow?.();
    target.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
  };
  return <AppLink {...rest} className={className ?? 'kr-inline-link'} to={to} onNavigate={follow}>{children}</AppLink>;
}
