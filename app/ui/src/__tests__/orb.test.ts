import { render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';

const listeners = new Map<string, (event: { payload: unknown }) => void>();

vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'orb' })
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (eventName: string, handler: (event: { payload: unknown }) => void) => {
    listeners.set(eventName, handler);
    return () => {
      listeners.delete(eventName);
    };
  })
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn()
}));

import App from '../App.svelte';
import OrbOverlay from '../components/OrbOverlay.svelte';
import { setLocale } from '../lib/i18n';
import { EVENT_CONFIRM_REQUEST, EVENT_STATE } from '../lib/ipc';

describe('OrbOverlay.svelte', () => {
  afterEach(() => {
    listeners.clear();
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
    document.documentElement.classList.remove('orb-mode');
    document.body.classList.remove('orb-mode');
  });

  it('hides when idle or muted and renders active state classes', () => {
    setLocale('en');

    const { rerender } = render(OrbOverlay, { props: { state: 'idle' } });
    expect(screen.queryByTestId('orb-overlay')).not.toBeInTheDocument();

    rerender({ state: 'muted' });
    expect(screen.queryByTestId('orb-overlay')).not.toBeInTheDocument();

    rerender({ state: 'listening' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--listening');

    rerender({ state: 'thinking' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--thinking');

    rerender({ state: 'speaking' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--speaking');

    rerender({ state: 'confirming' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--confirming');
  });

  it('transitions out of confirming in the orb window when the next emi:state arrives', async () => {
    setLocale('en');
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};

    render(App);

    await waitFor(() => {
      expect(listeners.has(EVENT_STATE)).toBe(true);
      expect(listeners.has(EVENT_CONFIRM_REQUEST)).toBe(true);
    });

    listeners.get(EVENT_CONFIRM_REQUEST)?.({
      payload: {
        call_id: 'call-orb-1',
        tool: 'run_cli',
        summary: 'Confirm test',
        args: { program: 'ls', args: [] },
        risk: 'high',
        timeout_secs: 20
      }
    });

    await waitFor(() => {
      expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--confirming');
    });

    listeners.get(EVENT_STATE)?.({
      payload: { state: 'listening', muted: false }
    });

    await waitFor(() => {
      expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--listening');
    });

    listeners.get(EVENT_STATE)?.({
      payload: { state: 'idle', muted: false }
    });

    await waitFor(() => {
      expect(screen.queryByTestId('orb-overlay')).not.toBeInTheDocument();
    });
  });
});
