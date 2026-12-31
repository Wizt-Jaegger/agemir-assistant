<script lang="ts">
  import { untrack } from 'svelte';
  import { setLocale, t } from '../lib/i18n';
  import {
    LLM_ASSETS,
    SILERO_VAD_ASSET,
    SUPERTONIC_TTS_ASSET,
    WHISPER_ASSETS,
    asrForTier,
    downloadModel,
    formatBytes,
    importLocalGguf,
    isCloudProvider,
    listAudioDevices,
    runBenchmark,
    saveConfig,
    startWakeEnrollment,
    testTts,
    toAppConfig,
    type AppConfig,
    type ConfigDto,
    type DownloadProgress,
    type HardwareReport,
    type Language,
    type ModelAssetSpec,
    type ModelTier
  } from '../lib/ipc';

  const TOTAL_STEPS = 9;
  const TAKE_COUNT = 5;
  const MODEL_TIERS: readonly ModelTier[] = ['tier1', 'tier2', 'tier3'];

  interface Props {
    config: ConfigDto;
    initialStep?: number;
    micLevel?: number;
    downloadProgress?: Record<string, DownloadProgress>;
    onComplete?: (saved: AppConfig) => void;
    onCancel?: () => void;
  }

  let {
    config,
    initialStep = 1,
    micLevel = 0,
    downloadProgress = {},
    onComplete,
    onCancel
  }: Props = $props();

  let step = $state(untrack(() => Math.min(TOTAL_STEPS, Math.max(1, initialStep))));
  let draft = $state<AppConfig>(untrack(() => toAppConfig(config)));

  let devices = $state<string[]>([]);
  let devicesLoaded = $state(false);
  let devicesError = $state<string | null>(null);

  let benchmark = $state<HardwareReport | null>(null);
  let benchmarkBusy = $state(false);
  let benchmarkError = $state<string | null>(null);

  let preferCloud = $state(false);
  let cloudDeferredSelected = $state(false);

  let downloading = $state(false);
  let downloadError = $state<string | null>(null);
  let localProgress = $state<Record<string, DownloadProgress>>({});
  let ggufImportPath = $state('');
  let importStatus = $state<string | null>(null);
  let importError = $state<string | null>(null);

  let takes = $state<string[]>(
    untrack(() => {
      const initial = Array.from({ length: TAKE_COUNT }, (_, idx) => config.wake_variants[idx] ?? '');
      return initial;
    })
  );
  let enrollBusy = $state(false);
  let enrollNote = $state<string | null>(null);
  let enrollError = $state<string | null>(null);

  let ttsBusy = $state(false);
  let ttsResult = $state<string | null>(null);
  let ttsError = $state<string | null>(null);

  let saving = $state(false);
  let saveError = $state<string | null>(null);

  const micPercent = $derived(Math.round(Math.max(0, Math.min(1, micLevel)) * 100));
  const whisperBundle = $derived(WHISPER_ASSETS[draft.selected_asr]);
  const llmAsset = $derived(LLM_ASSETS[draft.selected_tier]);
  const downloadableAssets = $derived<ModelAssetSpec[]>([
    ...whisperBundle,
    SUPERTONIC_TTS_ASSET,
    llmAsset
  ]);
  const totalDownloadBytes = $derived(
    downloadableAssets.reduce((sum, asset) => sum + asset.sizeBytes, 0)
  );
  const whisperTotalBytes = $derived(whisperBundle.reduce((sum, asset) => sum + asset.sizeBytes, 0));

  function progressFor(id: string): DownloadProgress | undefined {
    const local = localProgress[id];
    if (local?.status === 'done' || local?.status === 'error') {
      return local;
    }
    return downloadProgress[id] ?? local;
  }

  function progressPercent(item: ModelAssetSpec): number {
    const p = progressFor(item.id);
    if (!p) {
      return 0;
    }
    if (p.status === 'done' || p.status === 'verifying') {
      return 100;
    }
    const denom = p.total_bytes || item.sizeBytes || 1;
    return Math.min(100, Math.round((p.downloaded_bytes / denom) * 100));
  }

  function statusLabel(item: ModelAssetSpec): string {
    const p = progressFor(item.id);
    if (!p) {
      return $t('wizard.models.statusIdle');
    }
    switch (p.status) {
      case 'downloading':
        return $t('wizard.models.statusDownloading', { percent: progressPercent(item) });
      case 'verifying':
        return $t('wizard.models.statusVerifying');
      case 'done':
        return $t('wizard.models.statusDone');
      case 'error':
        return $t('wizard.models.statusError');
    }
  }

  async function refreshDevices(): Promise<void> {
    devicesError = null;
    try {
      devices = await listAudioDevices();
    } catch (err) {
      devicesError = $t('wizard.mic.errorLoading', { error: String(err) });
      devices = [];
    } finally {
      devicesLoaded = true;
    }
  }

  $effect(() => {
    if (step === 3 && !devicesLoaded) {
      void refreshDevices();
    }
  });

  function chooseLanguage(lang: Language): void {
    draft.language = lang;
    setLocale(lang);
  }

  function selectTier(tier: ModelTier): void {
    preferCloud = false;
    cloudDeferredSelected = false;
    draft.selected_tier = tier;
    draft.selected_asr = asrForTier(tier);
    if (draft.provider !== 'ollama') {
      draft.provider = 'llama';
    }
  }

  function chooseCloud(): void {
    preferCloud = true;
    cloudDeferredSelected = true;
    if (!draft.cloud_consent_given && isCloudProvider(draft.provider)) {
      draft.provider = 'llama';
    }
  }

  async function executeBenchmark(): Promise<void> {
    benchmarkBusy = true;
    benchmarkError = null;
    try {
      const report = await runBenchmark();
      benchmark = report;
      draft.selected_asr = report.recommended_asr;
      if (report.recommend_cloud || report.recommended_tier === null) {
        preferCloud = true;
      } else {
        preferCloud = false;
        draft.selected_tier = report.recommended_tier;
      }
    } catch (err) {
      benchmarkError = $t('wizard.benchmark.errorRunning', { error: String(err) });
    } finally {
      benchmarkBusy = false;
    }
  }

  async function startDownloads(): Promise<void> {
    downloading = true;
    downloadError = null;
    let currentAsset: ModelAssetSpec | null = null;
    try {
      for (const asset of downloadableAssets) {
        currentAsset = asset;
        localProgress = {
          ...localProgress,
          [asset.id]: {
            id: asset.id,
            downloaded_bytes: 0,
            total_bytes: asset.sizeBytes,
            status: 'downloading'
          }
        };
        const path = await downloadModel(asset.id);
        if (asset.kind === 'llm') {
          draft.provider_models = { ...draft.provider_models, llama: path };
        }
        localProgress = {
          ...localProgress,
          [asset.id]: {
            id: asset.id,
            downloaded_bytes: asset.sizeBytes,
            total_bytes: asset.sizeBytes,
            status: 'done'
          }
        };
      }
    } catch (err) {
      if (currentAsset) {
        localProgress = {
          ...localProgress,
          [currentAsset.id]: {
            id: currentAsset.id,
            downloaded_bytes: 0,
            total_bytes: currentAsset.sizeBytes,
            status: 'error'
          }
        };
      }
      downloadError = $t('wizard.models.downloadError', { error: String(err) });
    } finally {
      downloading = false;
    }
  }

  async function handleImportGguf(): Promise<void> {
    const trimmed = ggufImportPath.trim();
    if (!trimmed) {
      return;
    }
    importStatus = null;
    importError = null;
    try {
      const imported = await importLocalGguf(trimmed);
      preferCloud = false;
      cloudDeferredSelected = false;
      draft.provider = 'llama';
      draft.provider_models = { ...draft.provider_models, llama: imported };
      importStatus = $t('wizard.models.importSuccess', { path: imported });
    } catch (err) {
      importError = $t('wizard.models.importError', { error: String(err) });
    }
  }

  async function enrollAllTakes(): Promise<void> {
    enrollBusy = true;
    enrollError = null;
    try {
      const res = await startWakeEnrollment(null);
      enrollNote = res.note;
      const next = Array.from({ length: TAKE_COUNT }, (_, idx) => {
        return res.wake_variants[idx] ?? res.wake_variants[0] ?? draft.wake_phrase;
      });
      takes = next;
      draft.wake_variants = next.filter((v) => v.trim().length > 0);
    } catch (err) {
      enrollError = $t('wizard.wake.errorEnrolling', { error: String(err) });
    } finally {
      enrollBusy = false;
    }
  }

  async function redoTake(index: number): Promise<void> {
    enrollBusy = true;
    enrollError = null;
    try {
      const res = await startWakeEnrollment(null);
      enrollNote = res.note;
      const replacement = res.wake_variants[0] ?? draft.wake_phrase;
      takes = takes.map((val, idx) => (idx === index ? replacement : val));
      draft.wake_variants = takes.filter((v) => v.trim().length > 0);
    } catch (err) {
      enrollError = $t('wizard.wake.errorEnrolling', { error: String(err) });
    } finally {
      enrollBusy = false;
    }
  }

  async function handleTestVoice(): Promise<void> {
    ttsBusy = true;
    ttsResult = null;
    ttsError = null;
    try {
      const res = await testTts(null, draft.language);
      ttsResult = res.spoken ? $t('wizard.voice.testSpoken', { backend: res.backend }) : res.message;
    } catch (err) {
      ttsError = $t('wizard.voice.testError', { error: String(err) });
    } finally {
      ttsBusy = false;
    }
  }

  async function finishWizard(): Promise<void> {
    saving = true;
    saveError = null;
    try {
      const cleanedVariants = takes.map((v) => v.trim()).filter((v) => v.length > 0);
      const existingVariants = draft.wake_variants.filter((v) => v.trim().length > 0);
      const wakePhrase = draft.wake_phrase.trim();
      const finalVariants =
        cleanedVariants.length > 0
          ? cleanedVariants
          : existingVariants.length > 0
            ? existingVariants
            : wakePhrase
              ? [wakePhrase]
              : [];
      const payload: AppConfig = {
        ...draft,
        provider:
          isCloudProvider(draft.provider) && !draft.cloud_consent_given
            ? 'llama'
            : draft.provider,
        wake_variants: finalVariants,
        onboarding_complete: true
      };
      await saveConfig(payload);
      onComplete?.(payload);
    } catch (err) {
      saveError = $t('wizard.autostart.saveError', { error: String(err) });
    } finally {
      saving = false;
    }
  }

  const tierSummaryLabel = $derived.by(() => {
    if (!benchmark) {
      return $t(`wizard.benchmark.${draft.selected_tier}`);
    }
    if (benchmark.recommend_cloud || benchmark.recommended_tier === null) {
      return $t('wizard.benchmark.cloudTier');
    }
    return $t(`wizard.benchmark.${benchmark.recommended_tier}`);
  });
</script>

<section class="card" data-testid="wizard">
  <div class="row-between" style="margin-bottom: 0.75rem;">
    <span class="badge badge-info">
      {$t('wizard.stepIndicator', { current: step, total: TOTAL_STEPS })}
    </span>
    {#if onCancel}
      <button type="button" class="btn btn-ghost btn-sm" onclick={onCancel}>
        {$t('common.cancel')}
      </button>
    {/if}
  </div>

  <div class="stepper" role="tablist" aria-label={$t('app.navWizard')}>
    {#each [1, 2, 3, 4, 5, 6, 7, 8, 9] as n (n)}
      <button
        type="button"
        role="tab"
        aria-selected={step === n}
        aria-label={$t('wizard.stepLabel', { n })}
        class="step-pip {step === n ? 'current' : n < step ? 'done' : ''}"
        onclick={() => (step = n)}
      ></button>
    {/each}
  </div>

  {#if step === 1}
    <div class="stack" data-testid="wizard-step-1">
      <img
        class="wizard-brand-logo"
        src="/emi-logo.svg"
        alt="Emi — Agemir Assistant"
        width="140"
        height="199"
      />
      <h1 class="section-title" style="font-size: 1.45rem;" data-testid="wizard-welcome-heading">
        {$t('wizard.welcome.heading')}
      </h1>
      <p class="section-desc">{$t('wizard.welcome.description')}</p>
      <div class="callout callout-warning" data-testid="wizard-local-disclaimer">
        <strong>{$t('wizard.welcome.disclaimerTitle')}</strong>
        <p style="margin-top: 0.35rem;">{$t('wizard.welcome.disclaimerBody')}</p>
      </div>
    </div>
  {:else if step === 2}
    <div class="stack" data-testid="wizard-step-2">
      <h2 class="section-title" style="font-size: 1.3rem;">{$t('wizard.language.heading')}</h2>
      <p class="section-desc">{$t('wizard.language.description')}</p>
      <div class="grid-2">
        <button
          type="button"
          class="option-card {draft.language === 'en' ? 'selected' : ''}"
          data-testid="lang-option-en"
          onclick={() => chooseLanguage('en')}
        >
          <span class="option-card-title">{$t('wizard.language.english')}</span>
          <span class="option-card-meta">{$t('wizard.language.englishDesc')}</span>
        </button>
        <button
          type="button"
          class="option-card {draft.language === 'es' ? 'selected' : ''}"
          data-testid="lang-option-es"
          onclick={() => chooseLanguage('es')}
        >
          <span class="option-card-title">{$t('wizard.language.spanish')}</span>
          <span class="option-card-meta">{$t('wizard.language.spanishDesc')}</span>
        </button>
      </div>
    </div>
  {:else if step === 3}
    <div class="stack" data-testid="wizard-step-3">
      <h2 class="section-title" style="font-size: 1.3rem;">{$t('wizard.mic.heading')}</h2>
      <p class="section-desc">{$t('wizard.mic.description')}</p>

      <div class="field">
        <label class="field-label" for="wizard-mic-select">{$t('wizard.mic.deviceLabel')}</label>
        <div class="row">
          <select
            id="wizard-mic-select"
            class="select"
            style="flex: 1;"
            data-testid="mic-select"
            value={draft.wake_device ?? ''}
            onchange={(e) => {
              const val = (e.currentTarget as HTMLSelectElement).value;
              draft.wake_device = val || null;
            }}
          >
            <option value="">{$t('wizard.mic.systemDefault')}</option>
            {#each devices as device (device)}
              <option value={device}>{device}</option>
            {/each}
          </select>
          <button type="button" class="btn" onclick={refreshDevices}>
            {$t('wizard.mic.refreshDevices')}
          </button>
        </div>
      </div>

      {#if devicesError}
        <div class="callout callout-danger">{devicesError}</div>
      {:else if devicesLoaded && devices.length === 0}
        <p class="section-desc">{$t('wizard.mic.noDevices')}</p>
      {/if}

      <div class="stack-sm">
        <div class="row-between">
          <span class="field-label">{$t('wizard.mic.meterLabel')}</span>
          <span class="mono" style="font-size: 0.82rem;">{micPercent}%</span>
        </div>
        <div
          class="meter-track"
          role="meter"
          aria-label={$t('wizard.mic.meterLabel')}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={micPercent}
          data-testid="mic-level-meter"
        >
          <div class="meter-fill" data-testid="mic-level-bar" style="width: {micPercent}%"></div>
        </div>
      </div>
    </div>
  {:else if step === 4}
    <div class="stack" data-testid="wizard-step-4">
      <h2 class="section-title" style="font-size: 1.3rem;">{$t('wizard.benchmark.heading')}</h2>
      <p class="section-desc">{$t('wizard.benchmark.description')}</p>

      <div>
        <button
          type="button"
          class="btn btn-primary"
          data-testid="benchmark-run"
          disabled={benchmarkBusy}
          onclick={executeBenchmark}
        >
          {benchmarkBusy ? $t('wizard.benchmark.running') : $t('wizard.benchmark.runButton')}
        </button>
      </div>

      {#if benchmarkError}
        <div class="callout callout-danger">{benchmarkError}</div>
      {/if}

      {#if benchmark}
        <div class="stack" data-testid="benchmark-result">
          <div class="grid-3">
            <div class="stat-tile">
              <div class="stat-label">{$t('wizard.benchmark.totalRam')}</div>
              <div class="stat-value mono">{formatBytes(benchmark.total_ram_bytes)}</div>
            </div>
            <div class="stat-tile">
              <div class="stat-label">{$t('wizard.benchmark.availRam')}</div>
              <div class="stat-value mono">{formatBytes(benchmark.avail_ram_bytes)}</div>
            </div>
            <div class="stat-tile">
              <div class="stat-label">{$t('wizard.benchmark.cpuCores')}</div>
              <div class="stat-value mono">{benchmark.cpu_cores}</div>
            </div>
            <div class="stat-tile">
              <div class="stat-label">{$t('wizard.benchmark.simd')}</div>
              <div class="stat-value mono">
                {benchmark.has_avx2 ? 'AVX2' : ''}{benchmark.has_avx2 && benchmark.has_sse42 ? ' / ' : ''}{benchmark.has_sse42 ? 'SSE4.2' : ''}{!benchmark.has_avx2 && !benchmark.has_sse42 ? 'Scalar' : ''}
              </div>
            </div>
            <div class="stat-tile">
              <div class="stat-label">{$t('wizard.benchmark.memBw')}</div>
              <div class="stat-value mono">{benchmark.mem_bw_mbps} MB/s</div>
            </div>
            <div class="stat-tile">
              <div class="stat-label">{$t('wizard.benchmark.tierLabel')}</div>
              <div class="stat-value" data-testid="benchmark-tier">{tierSummaryLabel}</div>
            </div>
          </div>
        </div>
      {/if}
    </div>
  {:else if step === 5}
    <div class="stack" data-testid="wizard-step-5">
      <h2 class="section-title" style="font-size: 1.3rem;">
        {$t('wizard.recommendation.heading')}
      </h2>
      <p class="section-desc">{$t('wizard.recommendation.description')}</p>

      {#if benchmark?.recommend_cloud || preferCloud}
        <div class="callout callout-warning stack-sm" data-testid="cloud-recommendation">
          <strong>{$t('wizard.recommendation.cloudTitle')}</strong>
          <p>{$t('wizard.recommendation.cloudBody')}</p>
          <div class="row">
            <button
              type="button"
              class="btn btn-primary btn-sm"
              data-testid="recommend-cloud-btn"
              onclick={chooseCloud}
            >
              {$t('wizard.recommendation.useCloud')}
            </button>
            <button
              type="button"
              class="btn btn-sm"
              data-testid="recommend-local-btn"
              onclick={() => selectTier('tier1')}
            >
              {$t('wizard.recommendation.useLocal')}
            </button>
          </div>
          {#if cloudDeferredSelected}
            <p class="section-desc" data-testid="cloud-deferred-note">
              {$t('wizard.recommendation.cloudDeferredNote')}
            </p>
          {/if}
        </div>
      {/if}

      <div class="stack-sm" data-testid="tier-recommendation">
        {#each MODEL_TIERS as tier (tier)}
          <button
            type="button"
            class="option-card {!preferCloud && draft.selected_tier === tier ? 'selected' : ''}"
            onclick={() => selectTier(tier)}
          >
            <span class="option-card-title">{$t(`wizard.recommendation.${tier}Title`)}</span>
            <span class="option-card-meta">{$t(`wizard.recommendation.${tier}Meta`)}</span>
          </button>
        {/each}
      </div>
    </div>
  {:else if step === 6}
    <div class="stack" data-testid="wizard-step-6">
      <h2 class="section-title" style="font-size: 1.3rem;">{$t('wizard.models.heading')}</h2>
      <p class="section-desc">{$t('wizard.models.description')}</p>

      <div class="callout callout-success" data-testid="silero-bundled-note">
        {$t('wizard.models.sileroNote', { size: formatBytes(SILERO_VAD_ASSET.sizeBytes) })}
      </div>

      <div class="section-card" data-testid="model-download-list">
        <div class="row-between">
          <strong>{$t('wizard.models.whisperGroup', { asr: draft.selected_asr })}</strong>
          <span class="mono">{formatBytes(whisperTotalBytes)}</span>
        </div>
        <div class="row-between">
          <strong>{$t('wizard.models.ttsGroup')}</strong>
          <span class="mono">{formatBytes(SUPERTONIC_TTS_ASSET.sizeBytes)}</span>
        </div>
        <div class="row-between">
          <strong>{$t('wizard.models.llmGroup', { tier: draft.selected_tier })}</strong>
          <span class="mono">{formatBytes(llmAsset.sizeBytes)}</span>
        </div>
        <div class="row-between" style="border-top: 1px solid var(--border); padding-top: 0.65rem;">
          <span>{$t('wizard.models.totalSize', { size: formatBytes(totalDownloadBytes) })}</span>
          <button
            type="button"
            class="btn btn-primary btn-sm"
            data-testid="download-models-btn"
            disabled={downloading}
            onclick={startDownloads}
          >
            {downloading ? $t('wizard.models.downloading') : $t('wizard.models.downloadAll')}
          </button>
        </div>

        <div class="stack-sm">
          {#each downloadableAssets as asset (asset.id)}
            <div class="stack-sm" data-testid="download-progress-{asset.id}">
              <div class="row-between" style="font-size: 0.82rem;">
                <span>{asset.label} ({formatBytes(asset.sizeBytes)})</span>
                <span class="badge badge-info">{statusLabel(asset)}</span>
              </div>
              <div class="progress-track">
                <div class="progress-fill" style="width: {progressPercent(asset)}%"></div>
              </div>
            </div>
          {/each}
        </div>
      </div>

      {#if downloadError}
        <div class="callout callout-danger">{downloadError}</div>
      {/if}

      <div class="section-card">
        <h3 class="section-title" style="font-size: 0.95rem;">
          {$t('wizard.models.importHeading')}
        </h3>
        <div class="row">
          <label class="field-label" for="gguf-import-input" style="position: absolute; left: -9999px;">
            {$t('wizard.models.importLabel')}
          </label>
          <input
            id="gguf-import-input"
            type="text"
            class="input mono"
            style="flex: 1;"
            placeholder={$t('wizard.models.importPlaceholder')}
            data-testid="gguf-import-path"
            bind:value={ggufImportPath}
          />
          <button
            type="button"
            class="btn"
            data-testid="gguf-import-btn"
            onclick={handleImportGguf}
          >
            {$t('wizard.models.importButton')}
          </button>
        </div>
        {#if importStatus}
          <div class="callout callout-success">{importStatus}</div>
        {/if}
        {#if importError}
          <div class="callout callout-danger">{importError}</div>
        {/if}
      </div>
    </div>
  {:else if step === 7}
    <div class="stack" data-testid="wizard-step-7">
      <h2 class="section-title" style="font-size: 1.3rem;">{$t('wizard.wake.heading')}</h2>
      <p class="section-desc">
        {$t('wizard.wake.description', { phrase: draft.wake_phrase })}
      </p>

      <div class="row">
        <div class="field" style="flex: 1; min-width: 200px;">
          <label class="field-label" for="wizard-wake-phrase">{$t('wizard.wake.phraseLabel')}</label>
          <input
            id="wizard-wake-phrase"
            type="text"
            class="input"
            bind:value={draft.wake_phrase}
          />
        </div>
        <button
          type="button"
          class="btn btn-primary"
          style="align-self: flex-end;"
          data-testid="wake-enroll-btn"
          disabled={enrollBusy}
          onclick={enrollAllTakes}
        >
          {enrollBusy ? $t('wizard.wake.enrolling') : $t('wizard.wake.enrollButton')}
        </button>
      </div>

      {#if enrollNote}
        <div class="callout">{enrollNote}</div>
      {/if}
      {#if enrollError}
        <div class="callout callout-danger">{enrollError}</div>
      {/if}

      <div class="stack-sm" data-testid="wake-takes-list">
        {#each [0, 1, 2, 3, 4] as idx (idx)}
          <div class="list-item" data-testid="wake-take-{idx}">
            <div class="stack-sm" style="gap: 0.15rem;">
              <span class="field-label">{$t('wizard.wake.takeLabel', { n: idx + 1 })}</span>
              <span class="mono" data-testid="wake-take-transcript-{idx}">
                {takes[idx] || $t('wizard.wake.emptyTake')}
              </span>
            </div>
            <button
              type="button"
              class="btn btn-sm"
              data-testid="wake-take-redo-{idx}"
              disabled={enrollBusy}
              onclick={() => redoTake(idx)}
            >
              {$t('wizard.wake.redoButton')}
            </button>
          </div>
        {/each}
      </div>
    </div>
  {:else if step === 8}
    <div class="stack" data-testid="wizard-step-8">
      <h2 class="section-title" style="font-size: 1.3rem;">{$t('wizard.voice.heading')}</h2>
      <p class="section-desc">{$t('wizard.voice.description')}</p>

      <div class="field">
        <label class="field-label" for="wizard-voice-select">{$t('wizard.voice.voiceLabel')}</label>
        <input
          id="wizard-voice-select"
          type="text"
          class="input"
          data-testid="voice-select"
          placeholder={$t('wizard.voice.customVoicePlaceholder')}
          value={draft.tts_voice ?? ''}
          oninput={(e) => {
            const val = (e.currentTarget as HTMLInputElement).value;
            draft.tts_voice = val.trim() ? val : null;
          }}
        />
        <span class="section-desc" style="font-size: 0.8rem;">
          {$t('wizard.voice.defaultVoice')}
        </span>
      </div>

      <div class="row">
        <button
          type="button"
          class="btn btn-primary"
          data-testid="test-voice-btn"
          disabled={ttsBusy}
          onclick={handleTestVoice}
        >
          {ttsBusy ? $t('wizard.voice.testing') : $t('wizard.voice.testButton')}
        </button>
      </div>

      {#if ttsResult}
        <div class="callout callout-success" data-testid="tts-test-result">{ttsResult}</div>
      {/if}
      {#if ttsError}
        <div class="callout callout-danger">{ttsError}</div>
      {/if}
    </div>
  {:else}
    <div class="stack" data-testid="wizard-step-9">
      <h2 class="section-title" style="font-size: 1.3rem;">{$t('wizard.autostart.heading')}</h2>
      <p class="section-desc">{$t('wizard.autostart.description')}</p>

      <label class="toggle-row">
        <span>{$t('wizard.autostart.toggleLabel')}</span>
        <input
          type="checkbox"
          data-testid="autostart-toggle"
          bind:checked={draft.autostart}
        />
      </label>

      <div class="section-card">
        <h3 class="section-title" style="font-size: 0.95rem;">
          {$t('wizard.autostart.summaryTitle')}
        </h3>
        <div class="grid-2">
          <div class="stat-tile">
            <div class="stat-label">{$t('wizard.autostart.summaryLang')}</div>
            <div class="stat-value">{draft.language.toUpperCase()}</div>
          </div>
          <div class="stat-tile">
            <div class="stat-label">{$t('wizard.autostart.summaryProvider')}</div>
            <div class="stat-value">{$t(`settings.providers.${draft.provider}`)}</div>
          </div>
          <div class="stat-tile">
            <div class="stat-label">{$t('wizard.autostart.summaryTier')}</div>
            <div class="stat-value">{draft.selected_tier}</div>
          </div>
          <div class="stat-tile">
            <div class="stat-label">{$t('wizard.autostart.summaryVariants')}</div>
            <div class="stat-value mono">
              {takes.filter((v) => v.trim().length > 0).length}
            </div>
          </div>
        </div>
      </div>

      {#if saveError}
        <div class="callout callout-danger">{saveError}</div>
      {/if}
    </div>
  {/if}

  <div class="wizard-footer">
    <button
      type="button"
      class="btn"
      data-testid="wizard-back"
      disabled={step === 1}
      onclick={() => (step = Math.max(1, step - 1))}
    >
      {$t('common.back')}
    </button>

    {#if step < TOTAL_STEPS}
      <button
        type="button"
        class="btn btn-primary"
        data-testid="wizard-next"
        onclick={() => (step = Math.min(TOTAL_STEPS, step + 1))}
      >
        {$t('common.next')}
      </button>
    {:else}
      <button
        type="button"
        class="btn btn-primary"
        data-testid="wizard-finish"
        disabled={saving}
        onclick={finishWizard}
      >
        {saving ? $t('common.loading') : $t('common.finish')}
      </button>
    {/if}
  </div>
</section>
