import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConfirmEventPayload } from '../lib/ipc';

const mockInvoke = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args)
}));

import ConfirmPopup from '../components/ConfirmPopup.svelte';
import { setLocale } from '../lib/i18n';

const sampleRequest: ConfirmEventPayload = {
  call_id: 'call-abc-123',
  tool: 'run_cli',
  summary: 'Run ls -la in workspace',
  args: { program: 'ls', args: ['-la'] },
  risk: 'high',
  timeout_secs: 20
};

describe('ConfirmPopup.svelte', () => {
  beforeEach(() => {
    setLocale('en');
    mockInvoke.mockReset();
    mockInvoke.mockResolvedValue(true);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('submits exact callId on Approve and Deny', async () => {
    const onResolved = vi.fn();
    const { unmount } = render(ConfirmPopup, {
      props: { request: sampleRequest, onResolved }
    });

    expect(screen.getByTestId('confirm-tool')).toHaveTextContent('run_cli');
    expect(screen.getByTestId('confirm-risk-badge')).toHaveTextContent(/high/i);
    expect(screen.getByTestId('confirm-remember')).toBeInTheDocument();
    expect(screen.getByTestId('confirm-voice-indicator')).toBeInTheDocument();

    await fireEvent.click(screen.getByTestId('confirm-approve'));
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('submit_confirmation', {
        callId: 'call-abc-123',
        approved: true
      });
      expect(onResolved).toHaveBeenCalledWith(true);
    });

    unmount();
    mockInvoke.mockClear();

    render(ConfirmPopup, {
      props: { request: { ...sampleRequest, call_id: 'call-deny-456' } }
    });
    await fireEvent.click(screen.getByTestId('confirm-deny'));
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('submit_confirmation', {
        callId: 'call-deny-456',
        approved: false
      });
    });
  });

  it('auto-denies via submit_confirmation when 20s countdown reaches 0', async () => {
    vi.useFakeTimers();
    const onResolved = vi.fn();
    render(ConfirmPopup, {
      props: { request: sampleRequest, onResolved }
    });

    expect(screen.getByTestId('confirm-countdown-text')).toHaveTextContent('20');
    await vi.advanceTimersByTimeAsync(20_000);

    expect(mockInvoke).toHaveBeenCalledWith('submit_confirmation', {
      callId: 'call-abc-123',
      approved: false
    });
    expect(onResolved).toHaveBeenCalledWith(false);
  });

  it('hides Remember button when run_cli args contain non-string items', () => {
    render(ConfirmPopup, {
      props: {
        request: {
          ...sampleRequest,
          args: { program: 'echo', args: ['hello', 42] }
        }
      }
    });

    expect(screen.queryByTestId('confirm-remember')).not.toBeInTheDocument();
  });

  it('stops countdown before awaiting onRemember so auto-deny cannot race approval', async () => {
    vi.useFakeTimers();
    let resolveRemember!: () => void;
    const onRemember = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveRemember = resolve;
        })
    );
    const onResolved = vi.fn();

    render(ConfirmPopup, {
      props: { request: sampleRequest, onRemember, onResolved }
    });

    await fireEvent.click(screen.getByTestId('confirm-remember'));
    expect(onRemember).toHaveBeenCalledWith({ program: 'ls', args: ['-la'] });

    // Even after the full timeout elapses while saving the allowlist entry, auto-deny must not fire.
    await vi.advanceTimersByTimeAsync(25_000);
    expect(mockInvoke).not.toHaveBeenCalledWith('submit_confirmation', {
      callId: 'call-abc-123',
      approved: false
    });

    vi.useRealTimers();
    resolveRemember();
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('submit_confirmation', {
        callId: 'call-abc-123',
        approved: true
      });
      expect(onResolved).toHaveBeenCalledWith(true);
    });
  });

  it('uses badge-warning for confirm risk and restarts countdown if onRemember throws', async () => {
    vi.useFakeTimers();
    const onRemember = vi.fn().mockRejectedValue(new Error('save failed'));
    const onResolved = vi.fn();

    render(ConfirmPopup, {
      props: {
        request: { ...sampleRequest, risk: 'confirm', timeout_secs: 5 },
        onRemember,
        onResolved
      }
    });

    expect(screen.getByTestId('confirm-risk-badge')).toHaveClass('badge-warning');

    await vi.advanceTimersByTimeAsync(2_000);
    await fireEvent.click(screen.getByTestId('confirm-remember'));
    await vi.waitFor(() => {
      expect(screen.getByText(/save failed/i)).toBeInTheDocument();
    });

    // Remaining countdown (3s) must resume and auto-deny.
    await vi.advanceTimersByTimeAsync(3_000);
    expect(mockInvoke).toHaveBeenCalledWith('submit_confirmation', {
      callId: 'call-abc-123',
      approved: false
    });
    expect(onResolved).toHaveBeenCalledWith(false);
  });
});
