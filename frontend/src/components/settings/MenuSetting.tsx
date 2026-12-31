// KT-2767 — which buttons the menu shows. It applies at once, on every screen size.
import { PanelTop } from 'lucide-react';
import { MENU_PAGES, showInMenu, useHiddenPages } from '../../lib/menuPages';
import { Switch } from '../ui/Switch';

export function MenuSetting({ t }: { t: (key: string, ...args: (string | number)[]) => string }) {
  const hidden = useHiddenPages();
  return (
    <section id="settings-menu" className="set-preferences-panel" data-kind="menu">
      <div className="set-preferences-panel-head">
        <div className="set-preferences-panel-icon"><PanelTop size={16} /></div>
        <div>
          <h3>{t('config.menu')}</h3>
          <p>{t('config.menuHint')}</p>
        </div>
      </div>
      <div className="set-menu-pages">
        {MENU_PAGES.map(({ id, icon: Icon, label }) => (
          <Switch
            key={id}
            label={<span className="set-menu-page"><Icon size={14} aria-hidden="true" /> {t(label)}</span>}
            description={id === 'settings' ? t('config.menuAlways') : id === 'pages' ? t('config.menuArtifacts') : undefined}
            disabled={id === 'settings'}
            checked={!hidden.includes(id)}
            onChange={shown => showInMenu(id, shown)}
          />
        ))}
      </div>
    </section>
  );
}
