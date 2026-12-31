<script lang="ts">
  import { t } from '../lib/i18n';
  import type { OrbState } from '../lib/ipc';

  interface Props {
    state: OrbState;
    labelOverride?: string;
  }

  let { state, labelOverride }: Props = $props();

  const isVisible = $derived(state !== 'idle' && state !== 'muted');
  const label = $derived(labelOverride ?? (isVisible ? $t(`orb.${state}`) : ''));
</script>

{#if isVisible}
  <div
    class="orb-overlay orb--{state}"
    role="status"
    aria-live="polite"
    aria-label={label}
    data-testid="orb-overlay"
    data-state={state}
  >
    <div class="orb-stage">
      <div class="orb-ring orb-ring-outer" aria-hidden="true"></div>
      <div class="orb-ring orb-ring-inner" aria-hidden="true"></div>
      <div class="orb-core" data-testid="orb-core" aria-hidden="true"></div>
    </div>
    <span class="orb-label" data-testid="orb-label">{label}</span>
  </div>
{/if}
