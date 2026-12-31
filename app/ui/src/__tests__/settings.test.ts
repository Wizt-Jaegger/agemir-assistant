import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConfigDto } from '../lib/ipc';

const mockInvoke = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args)
}));

import Settings from '../components/Settings.svelte';
import { setLocale } from '../lib/i18n';

function configWithKeys(overrides: Partial<ConfigDto> = {}): ConfigDto {
  return {
    language: 'en',
    wake_phrase: 'ok emi',
    wake_variants: ['ok emi', 'okay emi'],
    wake_device: 'Built-in Mic',
    wake_threshold: 0.8,
    selected_tier: 'tier2',
    selected_asr: 'base',
    provider: 'llama',
    provider_models: { llama: '/models/qwen.gguf' },
    provider_base_urls: { ollama: 'http://127.0.0.1:11434' },
    cloud_consent_given: false,
    tts_voice: null,
    autostart: false,
    allowlist: [{ program: 'ls', args: ['-la'] }],
    onboarding_complete: true,
    api_key_set: true,
    provider_api_keys_set: {
      openai: true,
      gemini: false,
      anthropic: false
    },
    simulate: false,
    ...overrides
  };
}

describe('Settings.svelte', () => {
  beforeEach(() => {
    setLocale('en');
    mockInvoke.mockReset();
    mockInvoke.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case 'read_audit_log':
          return [
            {
              ts: '2026-12-30T12:00:00Z',
              request_id: 'req-1',
              tool: 'run_cli',
              args: { program: 'ls', args: ['-la'] },
              risk: 'medium',
              confirmed: true,
              ok: true,
              status: 'ok',
              duration_ms: 12
            }
          ];
        case 'read_memory_file':
          return '- Prefers concise answers';
        case 'save_config':
        case 'set_api_key':
        case 'save_memory_file':
          return null;
        case 'test_provider_connection':
          return { ok: true, provider: 'gemini', message: 'gemini connection verified' };
        default:
          return null;
      }
    });
  });

  it('opens CloudConsentModal before saving a cloud provider and keeps password field write-only', async () => {
    const onRerunWizardStep = vi.fn();
    render(Settings, {
      props: {
        config: configWithKeys(),
        onRerunWizardStep
      }
    });

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('read_audit_log', { limit: 100 });
      expect(mockInvoke).toHaveBeenCalledWith('read_memory_file', { file: 'profile' });
    });

    const providerSelect = screen.getByTestId('provider-select') as HTMLSelectElement;

    // OpenAI has provider_api_keys_set.openai === true; password field MUST stay empty
    await fireEvent.change(providerSelect, { target: { value: 'openai' } });
    const keyInput = screen.getByTestId('provider-api-key-input') as HTMLInputElement;
    expect(keyInput.type).toBe('password');
    expect(keyInput.value).toBe('');
    expect(screen.getByTestId('provider-key-badge')).toHaveTextContent(/configured/i);

    // Gemini has provider_api_keys_set.gemini === false; per-provider badge updates
    await fireEvent.change(providerSelect, { target: { value: 'gemini' } });
    expect(keyInput.value).toBe('');
    expect(screen.getByTestId('provider-key-badge')).toHaveTextContent(/not configured/i);

    // Attempting to save cloud provider without consent opens CloudConsentModal first
    await fireEvent.click(screen.getByTestId('provider-save-btn'));
    expect(screen.getByTestId('cloud-consent-modal')).toBeInTheDocument();
    expect(screen.getByTestId('cloud-consent-modal')).toHaveTextContent(/8 KB/i);
    expect(mockInvoke).not.toHaveBeenCalledWith('save_config', expect.anything());

    // Cancel keeps config unsaved
    await fireEvent.click(screen.getByTestId('cloud-consent-cancel'));
    expect(screen.queryByTestId('cloud-consent-modal')).not.toBeInTheDocument();
    expect(mockInvoke).not.toHaveBeenCalledWith('save_config', expect.anything());

    // Confirming consent saves cloud_consent_given: true and provider: 'gemini'
    await fireEvent.click(screen.getByTestId('provider-save-btn'));
    await fireEvent.click(screen.getByTestId('cloud-consent-confirm'));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith(
        'save_config',
        expect.objectContaining({
          config: expect.objectContaining({
            provider: 'gemini',
            cloud_consent_given: true
          })
        })
      );
    });
  });

  it('handleSaveAll persists a typed API key on a cloud provider and syncs new allowlist entries', async () => {
    const { rerender } = render(Settings, {
      props: {
        config: configWithKeys({
          provider: 'gemini',
          cloud_consent_given: true
        })
      }
    });

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('read_audit_log', { limit: 100 });
    });

    const keyInput = screen.getByTestId('provider-api-key-input') as HTMLInputElement;
    await fireEvent.input(keyInput, { target: { value: 'sk-test-secret-123' } });
    await fireEvent.click(screen.getByTestId('settings-save-btn'));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('set_api_key', {
        provider: 'gemini',
        key: 'sk-test-secret-123'
      });
      expect(mockInvoke).toHaveBeenCalledWith(
        'save_config',
        expect.objectContaining({
          config: expect.objectContaining({
            provider: 'gemini',
            cloud_consent_given: true
          })
        })
      );
    });
    expect(keyInput.value).toBe('');

    // Simulate ConfirmPopup remembering a new CLI command while Settings is open.
    await rerender({
      config: configWithKeys({
        provider: 'gemini',
        cloud_consent_given: true,
        allowlist: [
          { program: 'ls', args: ['-la'] },
          { program: 'whoami', args: [] }
        ]
      })
    });
    await waitFor(() => {
      expect(screen.getByTestId('allowlist-list')).toHaveTextContent('whoami');
    });
  });

  it('hides base URL for llama and reverts cloud_consent_given if save_config fails', async () => {
    render(Settings, {
      props: {
        config: configWithKeys({ provider: 'llama', cloud_consent_given: false })
      }
    });

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('read_audit_log', { limit: 100 });
    });

    // Base URL input must be hidden for llama.
    expect(screen.queryByTestId('provider-base-url')).not.toBeInTheDocument();

    // Switching to gemini shows base URL input.
    const providerSelect = screen.getByTestId('provider-select') as HTMLSelectElement;
    await fireEvent.change(providerSelect, { target: { value: 'gemini' } });
    expect(screen.getByTestId('provider-base-url')).toBeInTheDocument();

    // Fail save_config after confirming consent modal; consent must revert.
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'save_config') {
        throw new Error('disk full');
      }
      return null;
    });

    await fireEvent.click(screen.getByTestId('provider-save-btn'));
    await fireEvent.click(screen.getByTestId('cloud-consent-confirm'));

    await waitFor(() => {
      expect(screen.getByText(/disk full/i)).toBeInTheDocument();
    });

    // Re-clicking Save must re-open CloudConsentModal since consent was reverted.
    await fireEvent.click(screen.getByTestId('provider-save-btn'));
    expect(screen.getByTestId('cloud-consent-modal')).toBeInTheDocument();
  });
});
