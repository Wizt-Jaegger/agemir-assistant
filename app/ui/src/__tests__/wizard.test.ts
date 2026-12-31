import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConfigDto, HardwareReport } from '../lib/ipc';

const mockInvoke = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args)
}));

import Wizard from '../components/Wizard.svelte';
import { setLocale } from '../lib/i18n';

function baseConfig(overrides: Partial<ConfigDto> = {}): ConfigDto {
  return {
    language: 'en',
    wake_phrase: 'ok emi',
    wake_variants: [],
    wake_device: null,
    wake_threshold: 0.8,
    selected_tier: 'tier1',
    selected_asr: 'tiny',
    provider: 'llama',
    provider_models: {},
    provider_base_urls: {},
    cloud_consent_given: false,
    tts_voice: null,
    autostart: false,
    allowlist: [],
    onboarding_complete: false,
    api_key_set: false,
    provider_api_keys_set: {
      openai: false,
      gemini: false,
      anthropic: false
    },
    simulate: false,
    ...overrides
  };
}

const lowRamReport: HardwareReport = {
  total_ram_bytes: 4_000_000_000,
  avail_ram_bytes: 2_000_000_000,
  cpu_cores: 4,
  has_avx2: false,
  has_sse42: true,
  mem_bw_mbps: 6500,
  recommended_tier: null,
  recommended_asr: 'tiny',
  recommend_cloud: true
};

describe('Wizard.svelte', () => {
  beforeEach(() => {
    setLocale('en');
    mockInvoke.mockReset();
    mockInvoke.mockImplementation(async (cmd: string, _args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'list_audio_devices':
          return ['Built-in Mic', 'USB Headset'];
        case 'run_benchmark':
          return lowRamReport;
        case 'start_wake_enrollment':
          return {
            wake_variants: ['ok emi', 'okay emi', 'ok amy', 'ok emmy', 'okay amy'],
            note: 'offline stub'
          };
        case 'test_tts':
          return { spoken: true, backend: 'os-tts', message: 'OK' };
        case 'download_model':
          return '/models/test.onnx';
        case 'import_local_gguf':
          return '/models/custom.gguf';
        case 'save_config':
          return null;
        default:
          return null;
      }
    });
  });

  it('walks through all 9 steps, shows cloud recommendation, and displays 5 wake transcripts with redo', async () => {
    const onComplete = vi.fn();
    render(Wizard, {
      props: {
        config: baseConfig(),
        micLevel: 0.42,
        downloadProgress: {},
        onComplete
      }
    });

    // Step 1: Welcome + local disclaimer
    expect(screen.getByTestId('wizard-step-1')).toBeInTheDocument();
    expect(screen.getByTestId('wizard-local-disclaimer')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 2: Language switches immediately EN -> ES and back
    expect(screen.getByTestId('wizard-step-2')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('lang-option-es'));
    expect(screen.getByText(/Idioma/i)).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('lang-option-en'));
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 3: Microphone picker + live level meter
    expect(screen.getByTestId('wizard-step-3')).toBeInTheDocument();
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('list_audio_devices');
    });
    expect(screen.getByTestId('mic-level-meter')).toBeInTheDocument();
    expect(screen.getByText('USB Headset')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 4: Hardware benchmark
    expect(screen.getByTestId('wizard-step-4')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('benchmark-run'));
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('run_benchmark');
      expect(screen.getByTestId('benchmark-result')).toBeInTheDocument();
    });
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 5: Cloud recommendation when recommend_cloud is true
    expect(screen.getByTestId('wizard-step-5')).toBeInTheDocument();
    expect(screen.getByTestId('cloud-recommendation')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 6: Model download (Silero VAD bundled + sizes) or local GGUF import
    expect(screen.getByTestId('wizard-step-6')).toBeInTheDocument();
    expect(screen.getByTestId('silero-bundled-note')).toHaveTextContent(/Silero VAD/i);
    expect(screen.getByTestId('model-download-list')).toHaveTextContent(/Supertonic 3/i);
    expect(screen.getByTestId('gguf-import-path')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 7: 5-take wake enrollment with transcripts + redo
    expect(screen.getByTestId('wizard-step-7')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('wake-enroll-btn'));
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('start_wake_enrollment', { takePaths: null });
    });
    expect(screen.getByTestId('wake-take-transcript-0')).toHaveTextContent('ok emi');
    expect(screen.getByTestId('wake-take-transcript-1')).toHaveTextContent('okay emi');
    expect(screen.getByTestId('wake-take-transcript-2')).toHaveTextContent('ok amy');
    expect(screen.getByTestId('wake-take-transcript-3')).toHaveTextContent('ok emmy');
    expect(screen.getByTestId('wake-take-transcript-4')).toHaveTextContent('okay amy');

    mockInvoke.mockImplementationOnce(async () => ({
      wake_variants: ['ok emi renewed'],
      note: null
    }));
    await fireEvent.click(screen.getByTestId('wake-take-redo-2'));
    await waitFor(() => {
      expect(screen.getByTestId('wake-take-transcript-2')).toHaveTextContent('ok emi renewed');
    });
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 8: Voice choice + Test voice
    expect(screen.getByTestId('wizard-step-8')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('test-voice-btn'));
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('test_tts', {
        text: null,
        language: 'en'
      });
    });
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 9: Autostart toggle + finish
    expect(screen.getByTestId('wizard-step-9')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('autostart-toggle'));
    await fireEvent.click(screen.getByTestId('wizard-finish'));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith(
        'save_config',
        expect.objectContaining({
          config: expect.objectContaining({
            autostart: true,
            onboarding_complete: true,
            wake_variants: ['ok emi', 'okay emi', 'ok emi renewed', 'ok emmy', 'okay amy']
          })
        })
      );
      expect(onComplete).toHaveBeenCalledTimes(1);
    });
  });

  it('keeps provider local when clicking cloud recommendation without consent', async () => {
    const onComplete = vi.fn();
    render(Wizard, {
      props: {
        config: baseConfig({ cloud_consent_given: false, provider: 'llama' }),
        initialStep: 4,
        onComplete
      }
    });

    await fireEvent.click(screen.getByTestId('benchmark-run'));
    await waitFor(() => {
      expect(screen.getByTestId('benchmark-result')).toBeInTheDocument();
    });
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Step 5: click "Use Cloud Provider (configure in Settings)"
    await fireEvent.click(screen.getByTestId('recommend-cloud-btn'));
    expect(screen.getByTestId('cloud-deferred-note')).toBeInTheDocument();

    // Jump to Step 9 and finish
    await fireEvent.click(screen.getByTestId('wizard-next'));
    await fireEvent.click(screen.getByTestId('wizard-next'));
    await fireEvent.click(screen.getByTestId('wizard-next'));
    await fireEvent.click(screen.getByTestId('wizard-next'));
    await fireEvent.click(screen.getByTestId('wizard-finish'));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith(
        'save_config',
        expect.objectContaining({
          config: expect.objectContaining({
            provider: 'llama',
            cloud_consent_given: false,
            onboarding_complete: true,
            wake_variants: ['ok emi']
          })
        })
      );
      expect(onComplete).toHaveBeenCalledTimes(1);
    });
  });

  it('marks failing download asset as error and resets preferCloud on GGUF import', async () => {
    mockInvoke.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case 'run_benchmark':
          return lowRamReport;
        case 'download_model':
          throw new Error('network down');
        case 'import_local_gguf':
          return '/models/custom.gguf';
        default:
          return null;
      }
    });

    render(Wizard, {
      props: {
        config: baseConfig(),
        initialStep: 4
      }
    });

    await fireEvent.click(screen.getByTestId('benchmark-run'));
    await waitFor(() => {
      expect(screen.getByTestId('benchmark-result')).toBeInTheDocument();
    });
    // Step 5: cloud recommendation is active; jump to Step 6.
    await fireEvent.click(screen.getByTestId('wizard-next'));
    expect(screen.getByTestId('cloud-recommendation')).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId('wizard-next'));

    // Failing download marks the first asset badge as Error.
    await fireEvent.click(screen.getByTestId('download-models-btn'));
    await waitFor(() => {
      expect(screen.getByTestId('download-progress-whisper-tiny-encoder')).toHaveTextContent(
        /error/i
      );
    });

    // Importing a local GGUF resets preferCloud and selects tier card again.
    await fireEvent.input(screen.getByTestId('gguf-import-path'), {
      target: { value: '/tmp/custom.gguf' }
    });
    await fireEvent.click(screen.getByTestId('gguf-import-btn'));
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('import_local_gguf', { path: '/tmp/custom.gguf' });
    });

    await fireEvent.click(screen.getByTestId('wizard-back'));
    const tierList = screen.getByTestId('tier-recommendation');
    expect(tierList.querySelector('.option-card.selected')).not.toBeNull();
  });
});
