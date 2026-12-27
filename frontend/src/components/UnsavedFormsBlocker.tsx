import { useEffect, useRef } from 'react';
import { useBlocker, useNavigate } from 'react-router';
import { guardOpenForms, hasUnsavedForm } from '../lib/unsavedForms';

/** KT-1909 — holds a navigation while a form on screen has unsaved input. */
export function UnsavedFormsBlocker() {
  const navigate = useNavigate();
  const blocker = useBlocker(({ currentLocation, nextLocation }) => hasUnsavedForm()
    && (currentLocation.pathname !== nextLocation.pathname || currentLocation.search !== nextLocation.search));
  const latest = useRef({ blocker, navigate });
  useEffect(() => { latest.current = { blocker, navigate }; });

  useEffect(() => {
    if (blocker.state !== 'blocked') return;
    const { location } = blocker;
    const release = () => {
      if (latest.current.blocker.state === 'blocked') latest.current.blocker.reset();
    };
    guardOpenForms(saved => {
      if (!saved) {
        blocker.proceed();
        return;
      }
      // The save may have moved the page: go to the address asked for from there.
      release();
      void latest.current.navigate(location, { state: location.state });
    }, release);
  }, [blocker]);

  return null;
}
