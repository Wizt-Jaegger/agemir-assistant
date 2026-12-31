<script lang="ts">
  import { onMount } from 'svelte';
  import ConfirmPopup from './components/ConfirmPopup.svelte';
  import OrbOverlay from './components/OrbOverlay.svelte';
  import Settings from './components/Settings.svelte';
  import Wizard from './components/Wizard.svelte';
  import { setLocale, t } from './lib/i18n';
  import {
    EVENT_CONFIRM_REQUEST,
    EVENT_DOWNLOAD_PROGRESS,
    EVENT_MIC_LEVEL,
    EVENT_STATE,
    defaultConfigDto,
    getConfig,
    getCurrentWindowLabel,
    isTauriRuntime,
    listenEvent,
    saveConfig,
    toAppConfig,
    type AllowlistEntry,
    type AppConfig,
    type CloudProvider,
    type ConfigDto,
    type ConfirmEventPayload,
    type DownloadProgress,
    type MicLevelPayload,
    type OrbState,
    type StateEventPayload,
    type TrayState
  } from './lib/ipc';

  type ViewMode = 'wizard' | 'settings';

  const windowLabel = getCurrentWindowLabel();
  const isOrbWindow = windowLabel === 'orb';

  let config = $state<ConfigDto | null>(null);
  let loadError = $state<string | null>(null);
  let view = $state<ViewMode>('wizard');
  let wizardInitialStep = $state(1);

  let orbState = $state<OrbState>('idle');
  let simulate = $state(false);
  let micLevel = $state(0);
  let downloadProgress = $state<Record<string, DownloadProgress>>({});
  let activeConfirm = $state<ConfirmEventPayload | null>(null);

  function mapTrayToOrb(state: TrayState): OrbState {
    switch (state) {
      case 'listening':
        return 'listening';
      case 'thinking':
        return 'thinking';
      case 'acting':
        return 'speaking';
      case 'muted':
      case 'idle':
        return 'idle';
    }
  }

  onMount(() => {
    if (isOrbWindow) {
      document.documentElement.classList.add('orb-mode');
      document.body.classList.add('orb-mode');
    }

    const unlisteners: Array<() => void> = [];
    let disposed = false;

    async function init(): Promise<void> {
      try {
        const uState = await listenEvent<StateEventPayload>(EVENT_STATE, (payload) => {
          simulate = Boolean(payload.simulate);
          if (isOrbWindow || !activeConfirm) {
            orbState = mapTrayToOrb(payload.state);
          }
        });
        const uConfirm = await listenEvent<ConfirmEventPayload>(
          EVENT_CONFIRM_REQUEST,
          (payload) => {
            if (!isOrbWindow) {
              activeConfirm = payload;
            }
            orbState = 'confirming';
          }
        );
        const uDownload = await listenEvent<DownloadProgress>(
          EVENT_DOWNLOAD_PROGRESS,
          (payload) => {
            downloadProgress = { ...downloadProgress, [payload.id]: payload };
          }
        );
        const uMic = await listenEvent<MicLevelPayload>(EVENT_MIC_LEVEL, (payload) => {
          micLevel = payload.level;
        });

        if (disposed) {
          uState();
          uConfirm();
          uDownload();
          uMic();
          return;
        }
        unlisteners.push(uState, uConfirm, uDownload, uMic);
      } catch (err) {
        console.warn('Failed to subscribe to Tauri events:', err);
      }

      if (isOrbWindow) {
        return;
      }

      if (!isTauriRuntime()) {
        const fallback = defaultConfigDto();
        config = fallback;
        setLocale(fallback.language);
        view = 'wizard';
        return;
      }

      try {
        const loaded = await getConfig();
        config = loaded;
        simulate = Boolean(loaded.simulate);
        setLocale(loaded.language);
        view = !loaded.onboarding_complete ? 'wizard' : 'settings';
      } catch (err) {
        loadError = String(err);
        const fallback = defaultConfigDto();
        config = fallback;
        view = 'wizard';
      }
    }

    void init();

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  });

  function handleSaved(saved: AppConfig): void {
    if (!config) {
      return;
    }
    config = {
      ...config,
      ...saved
    };
  }

  function handleApiKeyStatusChange(provider: CloudProvider, configured: boolean): void {
    if (!config) {
      return;
    }
    const nextKeys = { ...config.provider_api_keys_set, [provider]: configured };
    const activeSet =
      config.provider === 'llama' || config.provider === 'ollama'
        ? Object.values(nextKeys).some(Boolean)
        : nextKeys[config.provider];
    config = {
      ...config,
      api_key_set: activeSet,
      provider_api_keys_set: nextKeys
    };
  }

  function handleWizardComplete(saved: AppConfig): void {
    handleSaved(saved);
    view = 'settings';
    wizardInitialStep = 1;
  }

  function handleRerunWizardStep(step: number): void {
    wizardInitialStep = step;
    view = 'wizard';
  }

  function handleConfirmResolved(): void {
    activeConfirm = null;
    orbState = 'idle';
  }

  async function handleRememberCommand(entry: AllowlistEntry): Promise<void> {
    if (!config) {
      return;
    }
    const exists = config.allowlist.some(
      (item) =>
        item.program === entry.program &&
        item.args.length === entry.args.length &&
        item.args.every((arg, idx) => arg === entry.args[idx])
    );
    if (exists) {
      return;
    }
    const updated: AppConfig = {
      ...toAppConfig(config),
      allowlist: [...config.allowlist, entry]
    };
    await saveConfig(updated);
    handleSaved(updated);
  }
</script>

{#if isOrbWindow}
  <main class="orb-window">
    <OrbOverlay state={orbState} />
  </main>
{:else}
  <div class="app-shell" data-testid="app-shell">
    <header class="topbar">
      <div class="brand">
        <img class="brand-mark-img" src="/emi-mark.svg" alt="" width="30" height="30" />
        <div>
          <div class="brand-title">{$t('app.title')}</div>
          <div class="brand-sub">{$t('app.subtitle')}</div>
        </div>
      </div>

      <div class="topbar-controls">
        {#if simulate}
          <span class="badge badge-warning" data-testid="simulate-badge">
            {$t('app.simulateBadge')}
          </span>
        {/if}

        <nav class="nav-tabs" aria-label={$t('app.title')}>
          <button
            type="button"
            class="nav-tab {view === 'wizard' ? 'active' : ''}"
            data-testid="nav-wizard"
            onclick={() => {
              wizardInitialStep = 1;
              view = 'wizard';
            }}
          >
            {$t('app.navWizard')}
          </button>
          <button
            type="button"
            class="nav-tab {view === 'settings' ? 'active' : ''}"
            data-testid="nav-settings"
            onclick={() => (view = 'settings')}
          >
            {$t('app.navSettings')}
          </button>
        </nav>
      </div>
    </header>

    <main class="main-content">
      {#if !isTauriRuntime()}
        <div class="callout" style="margin-bottom: 1rem;">
          {$t('app.previewModeNote')}
        </div>
      {/if}

      {#if loadError}
        <div class="callout callout-danger" style="margin-bottom: 1rem;">
          {$t('app.loadError', { error: loadError })}
        </div>
      {/if}

      {#if !config}
        <div class="card">{$t('app.loading')}</div>
      {:else if view === 'wizard'}
        <Wizard
          {config}
          initialStep={wizardInitialStep}
          {micLevel}
          {downloadProgress}
          onComplete={handleWizardComplete}
          onCancel={config.onboarding_complete ? () => (view = 'settings') : undefined}
        />
      {:else}
        <Settings
          {config}
          onRerunWizardStep={handleRerunWizardStep}
          onSaved={handleSaved}
          onApiKeyStatusChange={handleApiKeyStatusChange}
        />
      {/if}
    </main>

    {#if activeConfirm}
      <ConfirmPopup
        request={activeConfirm}
        onResolved={handleConfirmResolved}
        onRemember={handleRememberCommand}
      />
    {/if}
  </div>
{/if}
