<script lang="ts">
  import { untrack } from 'svelte';
  import { t } from '../lib/i18n';
  import type { CloudProvider } from '../lib/ipc';

  interface Props {
    open: boolean;
    provider: CloudProvider;
    onConfirm: () => void;
    onCancel: () => void;
  }

  let { open, provider, onConfirm, onCancel }: Props = $props();
  let confirmBtn = $state<HTMLButtonElement | null>(null);

  const providerLabel = $derived($t(`settings.providers.${provider}`));

  $effect(() => {
    if (open) {
      untrack(() => {
        confirmBtn?.focus();
      });
    }
  });

  function handleKeydown(event: KeyboardEvent): void {
    if (open && event.key === 'Escape') {
      event.preventDefault();
      onCancel();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div class="modal-backdrop" role="presentation">
    <div
      class="modal-dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="cloud-consent-title"
      aria-describedby="cloud-consent-body"
      data-testid="cloud-consent-modal"
    >
      <div class="stack-sm">
        <span class="badge badge-warning">{providerLabel}</span>
        <h2 id="cloud-consent-title" class="section-title">{$t('consent.heading')}</h2>
      </div>

      <p id="cloud-consent-body" class="section-desc">
        {$t('consent.body', { provider: providerLabel })}
      </p>

      <div class="callout callout-warning">
        {$t('consent.warning')}
      </div>

      <div class="row-between">
        <button
          type="button"
          class="btn"
          data-testid="cloud-consent-cancel"
          onclick={onCancel}
        >
          {$t('consent.cancel')}
        </button>
        <button
          type="button"
          class="btn btn-primary"
          bind:this={confirmBtn}
          data-testid="cloud-consent-confirm"
          onclick={onConfirm}
        >
          {$t('consent.confirm')}
        </button>
      </div>
    </div>
  </div>
{/if}
