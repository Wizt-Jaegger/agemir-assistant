import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';

export type Language = 'en' | 'es';
export type ProviderKind = 'llama' | 'ollama' | 'openai' | 'gemini' | 'anthropic';
export type CloudProvider = 'openai' | 'gemini' | 'anthropic';
export type ModelTier = 'tier1' | 'tier2' | 'tier3';
export type AsrSize = 'tiny' | 'base' | 'small';
export type TrayState = 'idle' | 'listening' | 'thinking' | 'acting' | 'muted';
export type OrbState = 'idle' | 'listening' | 'thinking' | 'speaking' | 'confirming' | 'acting' | 'muted';
export type MemoryFile = 'profile' | 'apps' | 'notes';

export const EVENT_STATE = 'emi:state';
export const EVENT_CONFIRM_REQUEST = 'emi:confirm_request';
export const EVENT_DOWNLOAD_PROGRESS = 'emi:download_progress';
export const EVENT_MIC_LEVEL = 'emi:mic_level';

export const CLOUD_PROVIDERS: readonly CloudProvider[] = ['openai', 'gemini', 'anthropic'];
export const ALL_PROVIDERS: readonly ProviderKind[] = [
  'llama',
  'ollama',
  'openai',
  'gemini',
  'anthropic'
];

export interface AllowlistEntry {
  program: string;
  args: string[];
}

export interface AppConfig {
  language: Language;
  wake_phrase: string;
  wake_variants: string[];
  wake_device: string | null;
  wake_threshold: number;
  selected_tier: ModelTier;
  selected_asr: AsrSize;
  provider: ProviderKind;
  provider_models: Record<string, string>;
  provider_base_urls: Record<string, string>;
  cloud_consent_given: boolean;
  tts_voice: string | null;
  autostart: boolean;
  allowlist: AllowlistEntry[];
  onboarding_complete: boolean;
}

export interface ConfigDto extends AppConfig {
  api_key_set: boolean;
  provider_api_keys_set: Record<CloudProvider, boolean>;
  simulate: boolean;
}

export interface HardwareReport {
  total_ram_bytes: number;
  avail_ram_bytes: number;
  cpu_cores: number;
  has_avx2: boolean;
  has_sse42: boolean;
  mem_bw_mbps: number;
  recommended_tier: ModelTier | null;
  recommended_asr: AsrSize;
  recommend_cloud: boolean;
}

export interface AuditEntry {
  ts: string;
  request_id: string;
  tool: string;
  args: unknown;
  risk: string;
  confirmed: boolean;
  ok: boolean;
  status: string;
  duration_ms: number;
}

export interface StateEventPayload {
  state: TrayState;
  muted: boolean;
  simulate?: boolean;
}

export interface ConfirmEventPayload {
  call_id: string;
  tool: string;
  summary: string;
  args: unknown;
  risk: string;
  timeout_secs: number;
}

export interface DownloadProgress {
  id: string;
  downloaded_bytes: number;
  total_bytes: number;
  status: 'downloading' | 'verifying' | 'done' | 'error';
}

export interface MicLevelPayload {
  level: number;
}

export interface WakeEnrollmentResult {
  wake_variants: string[];
  note: string | null;
}

export interface TtsTestResult {
  spoken: boolean;
  backend: string;
  message: string;
}

export interface ConnectionTestResult {
  ok: boolean;
  provider: ProviderKind;
  message: string;
}

export interface ModelAssetSpec {
  id: string;
  label: string;
  kind: 'vad' | 'asr' | 'tts' | 'llm';
  sizeBytes: number;
  license: string;
  bundled?: boolean;
}

/** Pinned catalog sizes synchronized with `assets/models.toml`. */
export const SILERO_VAD_ASSET: ModelAssetSpec = {
  id: 'silero_vad',
  label: 'Silero VAD',
  kind: 'vad',
  sizeBytes: 643_854,
  license: 'Apache-2.0',
  bundled: true
};

export const SUPERTONIC_TTS_ASSET: ModelAssetSpec = {
  id: 'supertonic-3-tts-int8',
  label: 'Supertonic 3 TTS (int8)',
  kind: 'tts',
  sizeBytes: 128_774_318,
  license: 'OpenRAIL-M'
};

export const WHISPER_ASSETS: Record<AsrSize, readonly ModelAssetSpec[]> = {
  tiny: [
    { id: 'whisper-tiny-encoder', label: 'Whisper tiny encoder', kind: 'asr', sizeBytes: 12_937_772, license: 'Apache-2.0' },
    { id: 'whisper-tiny-decoder', label: 'Whisper tiny decoder', kind: 'asr', sizeBytes: 89_855_401, license: 'Apache-2.0' },
    { id: 'whisper-tiny-tokens', label: 'Whisper tiny tokens', kind: 'asr', sizeBytes: 816_730, license: 'Apache-2.0' }
  ],
  base: [
    { id: 'whisper-base-encoder', label: 'Whisper base encoder', kind: 'asr', sizeBytes: 29_120_534, license: 'Apache-2.0' },
    { id: 'whisper-base-decoder', label: 'Whisper base decoder', kind: 'asr', sizeBytes: 130_672_026, license: 'Apache-2.0' },
    { id: 'whisper-base-tokens', label: 'Whisper base tokens', kind: 'asr', sizeBytes: 816_730, license: 'Apache-2.0' }
  ],
  small: [
    { id: 'whisper-small-encoder', label: 'Whisper small encoder', kind: 'asr', sizeBytes: 112_442_483, license: 'Apache-2.0' },
    { id: 'whisper-small-decoder', label: 'Whisper small decoder', kind: 'asr', sizeBytes: 262_226_114, license: 'Apache-2.0' },
    { id: 'whisper-small-tokens', label: 'Whisper small tokens', kind: 'asr', sizeBytes: 816_730, license: 'Apache-2.0' }
  ]
};

export const LLM_ASSETS: Record<ModelTier, ModelAssetSpec> = {
  tier1: {
    id: 'qwen2.5-1.5b-instruct-q4_k_m',
    label: 'Qwen2.5 1.5B Instruct (Q4_K_M)',
    kind: 'llm',
    sizeBytes: 1_117_320_736,
    license: 'Apache-2.0'
  },
  tier2: {
    id: 'qwen3-4b-instruct-2507-q4_k_m',
    label: 'Qwen3 4B Instruct (Q4_K_M)',
    kind: 'llm',
    sizeBytes: 2_497_281_120,
    license: 'Apache-2.0'
  },
  tier3: {
    id: 'qwen3-8b-q4_k_m',
    label: 'Qwen3 8B (Q4_K_M)',
    kind: 'llm',
    sizeBytes: 5_027_783_488,
    license: 'Apache-2.0'
  }
};

export const MEMORY_MAX_BYTES: Record<MemoryFile, number> = {
  profile: 2048,
  apps: 2048,
  notes: 3072
};

export function isCloudProvider(provider: ProviderKind): provider is CloudProvider {
  return provider === 'openai' || provider === 'gemini' || provider === 'anthropic';
}

export function asrForTier(tier: ModelTier): AsrSize {
  switch (tier) {
    case 'tier1':
      return 'tiny';
    case 'tier2':
      return 'base';
    case 'tier3':
      return 'small';
  }
}

export function toAppConfig(dto: ConfigDto): AppConfig {
  return {
    language: dto.language,
    wake_phrase: dto.wake_phrase,
    wake_variants: [...dto.wake_variants],
    wake_device: dto.wake_device,
    wake_threshold: dto.wake_threshold,
    selected_tier: dto.selected_tier,
    selected_asr: dto.selected_asr,
    provider: dto.provider,
    provider_models: { ...dto.provider_models },
    provider_base_urls: { ...dto.provider_base_urls },
    cloud_consent_given: dto.cloud_consent_given,
    tts_voice: dto.tts_voice,
    autostart: dto.autostart,
    allowlist: dto.allowlist.map((entry) => ({ program: entry.program, args: [...entry.args] })),
    onboarding_complete: dto.onboarding_complete
  };
}

export function defaultConfigDto(): ConfigDto {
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
    simulate: false
  };
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1_000_000_000) {
    return `${(bytes / 1_000_000_000).toFixed(2)} GB`;
  }
  if (bytes >= 1_000_000) {
    return `${(bytes / 1_000_000).toFixed(1)} MB`;
  }
  if (bytes >= 1_000) {
    return `${(bytes / 1_000).toFixed(1)} KB`;
  }
  return `${bytes} B`;
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function getCurrentWindowLabel(): string {
  if (!isTauriRuntime()) {
    return 'main';
  }
  try {
    return getCurrentWindow().label;
  } catch {
    return 'main';
  }
}

export async function listenEvent<T>(
  eventName: string,
  handler: (payload: T) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<T>(eventName, (event) => {
    handler(event.payload);
  });
}

export function getConfig(): Promise<ConfigDto> {
  return invoke<ConfigDto>('get_config');
}

export function saveConfig(config: AppConfig): Promise<null> {
  return invoke<null>('save_config', { config });
}

export function setApiKey(provider: CloudProvider, key: string): Promise<null> {
  return invoke<null>('set_api_key', { provider, key });
}

export function runBenchmark(): Promise<HardwareReport> {
  return invoke<HardwareReport>('run_benchmark');
}

export function downloadModel(modelId: string): Promise<string> {
  return invoke<string>('download_model', { modelId });
}

export function importLocalGguf(path: string): Promise<string> {
  return invoke<string>('import_local_gguf', { path });
}

export function listAudioDevices(): Promise<string[]> {
  return invoke<string[]>('list_audio_devices');
}

export function startWakeEnrollment(takePaths: string[] | null = null): Promise<WakeEnrollmentResult> {
  return invoke<WakeEnrollmentResult>('start_wake_enrollment', { takePaths });
}

export function testTts(
  text: string | null = null,
  language: Language | null = null
): Promise<TtsTestResult> {
  return invoke<TtsTestResult>('test_tts', { text, language });
}

export function submitConfirmation(callId: string, approved: boolean): Promise<boolean> {
  return invoke<boolean>('submit_confirmation', { callId, approved });
}

export function readAuditLog(limit: number | null = 100): Promise<AuditEntry[]> {
  return invoke<AuditEntry[]>('read_audit_log', { limit });
}

export function readMemoryFile(file: MemoryFile): Promise<string> {
  return invoke<string>('read_memory_file', { file });
}

export function saveMemoryFile(file: MemoryFile, content: string): Promise<null> {
  return invoke<null>('save_memory_file', { file, content });
}

export function setMute(muted: boolean): Promise<boolean> {
  return invoke<boolean>('set_mute', { muted });
}

export function killActiveAgent(): Promise<boolean> {
  return invoke<boolean>('kill_active_agent');
}

export function testProviderConnection(
  provider: ProviderKind,
  baseUrl: string | null = null,
  model: string | null = null
): Promise<ConnectionTestResult> {
  return invoke<ConnectionTestResult>('test_provider_connection', {
    provider,
    baseUrl,
    model
  });
}
