<script lang="ts">
  import { untrack } from 'svelte';
  import { setLocale, t } from '../lib/i18n';
  import {
    ALL_PROVIDERS,
    MEMORY_MAX_BYTES,
    isCloudProvider,
    readAuditLog,
    readMemoryFile,
    saveConfig,
    saveMemoryFile,
    setApiKey,
    testProviderConnection,
    toAppConfig,
    type AppConfig,
    type AuditEntry,
    type CloudProvider,
    type ConfigDto,
    type Language,
    type MemoryFile,
    type ProviderKind
  } from '../lib/ipc';
  import CloudConsentModal from './CloudConsentModal.svelte';

  type MemoryTab = MemoryFile | 'recent';

  interface Props {
    config: ConfigDto;
    onRerunWizardStep?: (step: number) => void;
    onSaved?: (saved: AppConfig) => void;
    onApiKeyStatusChange?: (provider: CloudProvider, configured: boolean) => void;
  }

  let { config, onRerunWizardStep, onSaved, onApiKeyStatusChange }: Props = $props();

  let draft = $state<AppConfig>(untrack(() => toAppConfig(config)));
  let wakeVariantsText = $state(untrack(() => config.wake_variants.join('\n')));
  let keyStatus = $state<Record<CloudProvider, boolean>>(
    untrack(() => ({
      openai: config.provider_api_keys_set?.openai ?? false,
      gemini: config.provider_api_keys_set?.gemini ?? false,
      anthropic: config.provider_api_keys_set?.anthropic ?? false
    }))
  );
  let apiKeyInput = $state('');

  let consentOpen = $state(false);
  let pendingConsentProvider = $state<CloudProvider>('gemini');
  let pendingSaveAction = $state<'provider' | 'all'>('provider');

  let providerNotice = $state<string | null>(null);
  let providerError = $state<string | null>(null);
  let connectionStatus = $state<{ ok: boolean; message: string } | null>(null);
  let testingConn = $state(false);

  let saveNotice = $state<string | null>(null);
  let saveError = $state<string | null>(null);

  let auditEntries = $state<AuditEntry[]>([]);
  let auditError = $state<string | null>(null);

  let activeMemoryTab = $state<MemoryTab>('profile');
  let memoryContent = $state('');
  let memoryNotice = $state<string | null>(null);
  let memoryError = $state<string | null>(null);

  const selectedIsCloud = $derived(isCloudProvider(draft.provider));
  const activeKeyConfigured = $derived(
    isCloudProvider(draft.provider) ? keyStatus[draft.provider] : false
  );
  const currentBaseUrl = $derived(draft.provider_base_urls[draft.provider] ?? '');
  const currentModel = $derived(draft.provider_models[draft.provider] ?? '');
  const memoryBytes = $derived(new TextEncoder().encode(memoryContent).length);

  async function refreshAudit(): Promise<void> {
    auditError = null;
    try {
      auditEntries = await readAuditLog(100);
    } catch (err) {
      auditError = String(err);
    }
  }

  async function loadMemoryTab(tab: MemoryTab): Promise<void> {
    activeMemoryTab = tab;
    memoryNotice = null;
    memoryError = null;
    if (tab === 'recent') {
      memoryContent = '';
      return;
    }
    try {
      memoryContent = await readMemoryFile(tab);
    } catch (err) {
      memoryError = String(err);
    }
  }

  let prevConfigAllowlist = untrack(() => config.allowlist);

  $effect(() => {
    const incoming = config.allowlist;
    if (incoming !== prevConfigAllowlist) {
      const added = incoming.filter(
        (entry) =>
          !prevConfigAllowlist.some(
            (old) =>
              old.program === entry.program &&
              old.args.length === entry.args.length &&
              old.args.every((arg, idx) => arg === entry.args[idx])
          )
      );
      prevConfigAllowlist = incoming;
      if (added.length > 0) {
        const merged = [...draft.allowlist];
        for (const entry of added) {
          const exists = merged.some(
            (item) =>
              item.program === entry.program &&
              item.args.length === entry.args.length &&
              item.args.every((arg, idx) => arg === entry.args[idx])
          );
          if (!exists) {
            merged.push({ program: entry.program, args: [...entry.args] });
          }
        }
        draft.allowlist = merged;
      }
    }
  });

  $effect(() => {
    void refreshAudit();
    void loadMemoryTab('profile');
  });

  function updateLanguage(lang: Language): void {
    draft.language = lang;
    setLocale(lang);
  }

  function updateProviderBaseUrl(value: string): void {
    const next = { ...draft.provider_base_urls };
    if (value.trim()) {
      next[draft.provider] = value;
    } else {
      delete next[draft.provider];
    }
    draft.provider_base_urls = next;
  }

  function updateProviderModel(value: string): void {
    const next = { ...draft.provider_models };
    if (value.trim()) {
      next[draft.provider] = value;
    } else {
      delete next[draft.provider];
    }
    draft.provider_models = next;
  }

  function handleProviderChange(nextProvider: ProviderKind): void {
    draft.provider = nextProvider;
    apiKeyInput = '';
    providerNotice = null;
    providerError = null;
    connectionStatus = null;
  }

  function syncWakeVariants(): void {
    draft.wake_variants = wakeVariantsText
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0);
  }

  async function persistPendingApiKey(): Promise<void> {
    if (isCloudProvider(draft.provider) && apiKeyInput.trim().length > 0) {
      const provider = draft.provider;
      const secret = apiKeyInput;
      await setApiKey(provider, secret);
      apiKeyInput = '';
      keyStatus = { ...keyStatus, [provider]: true };
      onApiKeyStatusChange?.(provider, true);
    }
  }

  async function persistProvider(): Promise<boolean> {
    providerNotice = null;
    providerError = null;
    try {
      await persistPendingApiKey();
      syncWakeVariants();
      await saveConfig(draft);
      providerNotice = $t('settings.providerSaved');
      onSaved?.(draft);
      return true;
    } catch (err) {
      providerError = $t('settings.providerError', { error: String(err) });
      return false;
    }
  }

  async function handleSaveProvider(): Promise<void> {
    if (isCloudProvider(draft.provider) && !draft.cloud_consent_given) {
      pendingConsentProvider = draft.provider;
      pendingSaveAction = 'provider';
      consentOpen = true;
      return;
    }
    await persistProvider();
  }

  async function persistAllSettings(): Promise<boolean> {
    saveNotice = null;
    saveError = null;
    try {
      await persistPendingApiKey();
      syncWakeVariants();
      await saveConfig(draft);
      saveNotice = $t('settings.savedNotice');
      onSaved?.(draft);
      return true;
    } catch (err) {
      saveError = $t('settings.saveError', { error: String(err) });
      return false;
    }
  }

  async function handleConsentConfirm(): Promise<void> {
    consentOpen = false;
    const prevConsent = draft.cloud_consent_given;
    draft.cloud_consent_given = true;
    const ok =
      pendingSaveAction === 'all' ? await persistAllSettings() : await persistProvider();
    if (!ok) {
      draft.cloud_consent_given = prevConsent;
    }
  }

  function handleConsentCancel(): void {
    consentOpen = false;
  }

  async function handleClearKey(): Promise<void> {
    if (!isCloudProvider(draft.provider)) {
      return;
    }
    const provider = draft.provider;
    providerNotice = null;
    providerError = null;
    try {
      await setApiKey(provider, '');
      apiKeyInput = '';
      keyStatus = { ...keyStatus, [provider]: false };
      onApiKeyStatusChange?.(provider, false);
      providerNotice = $t('settings.keyCleared');
    } catch (err) {
      providerError = $t('settings.providerError', { error: String(err) });
    }
  }

  async function handleTestConnection(): Promise<void> {
    testingConn = true;
    connectionStatus = null;
    try {
      const res = await testProviderConnection(
        draft.provider,
        currentBaseUrl.trim() || null,
        currentModel.trim() || null
      );
      connectionStatus = { ok: res.ok, message: res.message };
    } catch (err) {
      connectionStatus = { ok: false, message: String(err) };
    } finally {
      testingConn = false;
    }
  }

  function removeAllowlistEntry(index: number): void {
    draft.allowlist = draft.allowlist.filter((_, idx) => idx !== index);
  }

  async function handleSaveMemory(): Promise<void> {
    if (activeMemoryTab === 'recent') {
      return;
    }
    memoryNotice = null;
    memoryError = null;
    try {
      await saveMemoryFile(activeMemoryTab, memoryContent);
      memoryNotice = $t('settings.memorySaved', { file: activeMemoryTab });
    } catch (err) {
      memoryError = $t('settings.memoryError', { file: activeMemoryTab, error: String(err) });
    }
  }

  async function handleSaveAll(): Promise<void> {
    if (isCloudProvider(draft.provider) && !draft.cloud_consent_given) {
      pendingConsentProvider = draft.provider;
      pendingSaveAction = 'all';
      consentOpen = true;
      return;
    }
    await persistAllSettings();
  }
</script>

<div class="stack" data-testid="settings">
  <section class="card stack">
    <div class="row-between">
      <div>
        <h1 class="section-title" style="font-size: 1.45rem;" data-testid="settings-heading">
          {$t('settings.heading')}
        </h1>
        <p class="section-desc">{$t('settings.subtitle')}</p>
      </div>
      <button
        type="button"
        class="btn btn-primary"
        data-testid="settings-save-btn"
        onclick={handleSaveAll}
      >
        {$t('settings.saveAll')}
      </button>
    </div>

    {#if saveNotice}
      <div class="callout callout-success">{saveNotice}</div>
    {/if}
    {#if saveError}
      <div class="callout callout-danger">{saveError}</div>
    {/if}

    <!-- Language & Wizard Re-run -->
    <div class="section-card">
      <h2 class="section-title">{$t('settings.languageSection')}</h2>
      <div class="row">
        <button
          type="button"
          class="btn {draft.language === 'en' ? 'btn-primary' : ''}"
          onclick={() => updateLanguage('en')}
        >
          {$t('wizard.language.english')}
        </button>
        <button
          type="button"
          class="btn {draft.language === 'es' ? 'btn-primary' : ''}"
          onclick={() => updateLanguage('es')}
        >
          {$t('wizard.language.spanish')}
        </button>
      </div>
    </div>

    <div class="section-card">
      <h2 class="section-title">{$t('settings.rerunSection')}</h2>
      <p class="section-desc">{$t('settings.rerunDesc')}</p>
      <div class="row">
        {#each [1, 2, 3, 4, 5, 6, 7, 8, 9] as n (n)}
          <button
            type="button"
            class="btn btn-sm"
            data-testid="rerun-wizard-step-{n}"
            onclick={() => onRerunWizardStep?.(n)}
          >
            {n}. {$t(`wizard.steps.s${n}`)}
          </button>
        {/each}
      </div>
    </div>

    <!-- Wake Word Tuning -->
    <div class="section-card">
      <h2 class="section-title">{$t('settings.wakeSection')}</h2>
      <div class="grid-2">
        <div class="field">
          <label class="field-label" for="settings-wake-phrase">
            {$t('settings.wakePhraseLabel')}
          </label>
          <input
            id="settings-wake-phrase"
            type="text"
            class="input"
            bind:value={draft.wake_phrase}
          />
        </div>
        <div class="field">
          <label class="field-label" for="settings-wake-threshold">
            {$t('settings.wakeThresholdLabel')} ({draft.wake_threshold.toFixed(2)})
          </label>
          <input
            id="settings-wake-threshold"
            type="range"
            min="0.5"
            max="0.99"
            step="0.01"
            data-testid="wake-threshold-input"
            bind:value={draft.wake_threshold}
          />
        </div>
      </div>
      <div class="field">
        <label class="field-label" for="settings-wake-variants">
          {$t('settings.wakeVariantsLabel')}
        </label>
        <textarea
          id="settings-wake-variants"
          class="textarea mono"
          style="min-height: 92px;"
          data-testid="wake-variants-input"
          bind:value={wakeVariantsText}
        ></textarea>
      </div>
    </div>

    <!-- Provider & Credentials -->
    <div class="section-card">
      <div class="row-between">
        <h2 class="section-title">{$t('settings.providerSection')}</h2>
        {#if selectedIsCloud}
          <span
            class="badge {activeKeyConfigured ? 'badge-success' : 'badge-warning'}"
            data-testid="provider-key-badge"
          >
            {activeKeyConfigured ? $t('settings.keyConfigured') : $t('settings.keyNotConfigured')}
          </span>
        {:else}
          <span class="badge badge-info" data-testid="provider-key-badge">
            {$t('settings.keyNotRequired')}
          </span>
        {/if}
      </div>

      <div class="grid-2">
        <div class="field">
          <label class="field-label" for="settings-provider-select">
            {$t('settings.providerLabel')}
          </label>
          <select
            id="settings-provider-select"
            class="select"
            data-testid="provider-select"
            value={draft.provider}
            onchange={(e) =>
              handleProviderChange((e.currentTarget as HTMLSelectElement).value as ProviderKind)}
          >
            {#each ALL_PROVIDERS as provider (provider)}
              <option value={provider}>{$t(`settings.providers.${provider}`)}</option>
            {/each}
          </select>
        </div>

        <div class="field">
          <label class="field-label" for="settings-provider-model">
            {$t('settings.providerModelLabel')}
          </label>
          <input
            id="settings-provider-model"
            type="text"
            class="input mono"
            data-testid="provider-model"
            value={currentModel}
            oninput={(e) => updateProviderModel((e.currentTarget as HTMLInputElement).value)}
          />
        </div>
      </div>

      {#if draft.provider !== 'llama'}
        <div class="field">
          <label class="field-label" for="settings-provider-base-url">
            {$t('settings.providerBaseUrlLabel')}
          </label>
          <input
            id="settings-provider-base-url"
            type="text"
            class="input mono"
            data-testid="provider-base-url"
            value={currentBaseUrl}
            oninput={(e) => updateProviderBaseUrl((e.currentTarget as HTMLInputElement).value)}
          />
        </div>
      {/if}

      {#if selectedIsCloud}
        <div class="field">
          <label class="field-label" for="settings-api-key">
            {$t('settings.apiKeyLabel')}
          </label>
          <input
            id="settings-api-key"
            type="password"
            class="input mono"
            autocomplete="new-password"
            placeholder={$t('settings.apiKeyPlaceholder')}
            data-testid="provider-api-key-input"
            bind:value={apiKeyInput}
          />
          <span class="section-desc" style="font-size: 0.8rem;">
            {$t('settings.apiKeyHelp')}
          </span>
        </div>
      {/if}

      <div class="row">
        <button
          type="button"
          class="btn btn-primary"
          data-testid="provider-save-btn"
          onclick={handleSaveProvider}
        >
          {$t('settings.saveProviderButton')}
        </button>
        <button
          type="button"
          class="btn"
          data-testid="provider-test-btn"
          disabled={testingConn}
          onclick={handleTestConnection}
        >
          {testingConn ? $t('settings.testingConnection') : $t('settings.testConnectionButton')}
        </button>
        {#if selectedIsCloud && activeKeyConfigured}
          <button type="button" class="btn btn-danger btn-sm" onclick={handleClearKey}>
            {$t('settings.clearKeyButton')}
          </button>
        {/if}
      </div>

      {#if providerNotice}
        <div class="callout callout-success">{providerNotice}</div>
      {/if}
      {#if providerError}
        <div class="callout callout-danger">{providerError}</div>
      {/if}
      {#if connectionStatus}
        <div
          class="callout {connectionStatus.ok ? 'callout-success' : 'callout-danger'}"
          data-testid="provider-test-status"
        >
          {connectionStatus.message}
        </div>
      {/if}
    </div>

    <!-- CLI Allowlist -->
    <div class="section-card">
      <h2 class="section-title">{$t('settings.allowlistSection')}</h2>
      <p class="section-desc">{$t('settings.allowlistDesc')}</p>
      {#if draft.allowlist.length === 0}
        <p class="section-desc">{$t('settings.allowlistEmpty')}</p>
      {:else}
        <div class="stack-sm" data-testid="allowlist-list">
          {#each draft.allowlist as entry, idx (`${entry.program}-${entry.args.join(' ')}-${idx}`)}
            <div class="list-item">
              <code class="mono">{entry.program} {entry.args.join(' ')}</code>
              <button
                type="button"
                class="btn btn-danger btn-sm"
                data-testid="allowlist-remove-{idx}"
                onclick={() => removeAllowlistEntry(idx)}
              >
                {$t('common.remove')}
              </button>
            </div>
          {/each}
        </div>
      {/if}
    </div>

    <!-- Audit Log Viewer -->
    <div class="section-card">
      <div class="row-between">
        <div>
          <h2 class="section-title">{$t('settings.auditSection')}</h2>
          <p class="section-desc">{$t('settings.auditDesc')}</p>
        </div>
        <button
          type="button"
          class="btn btn-sm"
          data-testid="audit-refresh-btn"
          onclick={refreshAudit}
        >
          {$t('common.refresh')}
        </button>
      </div>

      {#if auditError}
        <div class="callout callout-danger">{auditError}</div>
      {:else if auditEntries.length === 0}
        <p class="section-desc">{$t('settings.auditEmpty')}</p>
      {:else}
        <div class="table-wrap" data-testid="audit-log-list">
          <table class="audit-table">
            <thead>
              <tr>
                <th>{$t('settings.auditCols.time')}</th>
                <th>{$t('settings.auditCols.tool')}</th>
                <th>{$t('settings.auditCols.args')}</th>
                <th>{$t('settings.auditCols.risk')}</th>
                <th>{$t('settings.auditCols.confirmed')}</th>
                <th>{$t('settings.auditCols.status')}</th>
                <th>{$t('settings.auditCols.duration')}</th>
              </tr>
            </thead>
            <tbody>
              {#each auditEntries as entry, idx (`${entry.request_id}-${entry.ts}-${idx}`)}
                <tr>
                  <td class="mono">{entry.ts}</td>
                  <td class="mono">{entry.tool}</td>
                  <td class="mono">{JSON.stringify(entry.args)}</td>
                  <td><span class="badge badge-info">{entry.risk}</span></td>
                  <td>{entry.confirmed ? $t('common.yes') : $t('common.no')}</td>
                  <td>{entry.status}</td>
                  <td class="mono">{entry.duration_ms}ms</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>

    <!-- Memory Editor -->
    <div class="section-card">
      <h2 class="section-title">{$t('settings.memorySection')}</h2>
      <p class="section-desc">{$t('settings.memoryDesc')}</p>

      <div class="row" role="tablist">
        {#each ['profile', 'apps', 'notes', 'recent'] as tab (tab)}
          <button
            type="button"
            role="tab"
            aria-selected={activeMemoryTab === tab}
            class="btn btn-sm {activeMemoryTab === tab ? 'btn-primary' : ''}"
            data-testid="memory-tab-{tab}"
            onclick={() => loadMemoryTab(tab as MemoryTab)}
          >
            {tab}.md
          </button>
        {/each}
      </div>

      {#if activeMemoryTab === 'recent'}
        <div class="callout" data-testid="memory-recent-readonly">
          {$t('settings.memoryRecentReadonly')}
        </div>
      {:else}
        <div class="stack-sm">
          <div class="row-between">
            <span class="field-label mono">{activeMemoryTab}.md</span>
            <span class="badge badge-info mono">
              {$t('settings.memorySize', {
                current: memoryBytes,
                max: MEMORY_MAX_BYTES[activeMemoryTab]
              })}
            </span>
          </div>
          <textarea
            class="textarea mono"
            data-testid="memory-editor"
            bind:value={memoryContent}
          ></textarea>
          <div>
            <button
              type="button"
              class="btn btn-primary btn-sm"
              data-testid="memory-save-btn"
              onclick={handleSaveMemory}
            >
              {$t('settings.memorySave')}
            </button>
          </div>
        </div>
      {/if}

      {#if memoryNotice}
        <div class="callout callout-success">{memoryNotice}</div>
      {/if}
      {#if memoryError}
        <div class="callout callout-danger">{memoryError}</div>
      {/if}
    </div>
  </section>
</div>

<CloudConsentModal
  open={consentOpen}
  provider={pendingConsentProvider}
  onConfirm={handleConsentConfirm}
  onCancel={handleConsentCancel}
/>
