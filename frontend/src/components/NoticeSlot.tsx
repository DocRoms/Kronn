// KT-1904 — one slot, one notice: the most urgent shows, a full-width toggle
// under it unfolds the others, each with its own action.
import { useId, useState } from 'react';
import { ChevronDown } from 'lucide-react';
import { Notice } from './ui/Notice';
import { Button } from './ui/Button';
import { useT } from '../lib/I18nContext';
import { rankNotices, SEVERITY_TONE, type NoticeSource, type RankedNotice, type SlotNotice } from '../lib/noticeSlot';
import './NoticeSlot.css';

function SlotItem({ notice }: { notice: RankedNotice }) {
  return (
    <Notice
      tone={SEVERITY_TONE[notice.severity]}
      {...(notice.title === undefined ? {} : { title: notice.title })}
      {...(notice.action === undefined ? {} : { action: notice.action })}
      {...(notice.onDismiss === undefined ? {} : { onDismiss: notice.onDismiss })}
      {...(notice.testId === undefined ? {} : { testId: notice.testId })}
      {...(notice.className === undefined ? {} : { className: notice.className })}
    >
      {notice.content}
    </Notice>
  );
}

export function NoticeSlot({ notices, sources, className, testId }: {
  notices: readonly SlotNotice[];
  /** The slot's severity and order table. */
  sources: readonly NoticeSource[];
  className?: string;
  testId?: string;
}) {
  const { t, tp } = useT();
  const [open, setOpen] = useState(false);
  const restId = useId();
  if (notices.length === 0) return null;
  const [first, ...rest] = rankNotices(notices, sources);
  return (
    <div className={className ? `notice-slot ${className}` : 'notice-slot'} data-testid={testId}>
      <SlotItem key={first.id} notice={first} />
      {rest.length > 0 && (
        <Button
          variant="ghost"
          size="sm"
          className="notice-slot-toggle"
          icon={<ChevronDown />}
          aria-expanded={open}
          aria-controls={open ? restId : undefined}
          onClick={() => setOpen(value => !value)}
        >
          {open ? t('noticeSlot.less') : tp('noticeSlot.more', rest.length, rest.length)}
        </Button>
      )}
      {open && rest.length > 0 && (
        <div id={restId} className="notice-slot-rest">
          {rest.map(notice => <SlotItem key={notice.id} notice={notice} />)}
        </div>
      )}
    </div>
  );
}
