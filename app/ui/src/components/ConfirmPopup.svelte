<script lang="ts">
  import { t } from '../lib/i18n';
  import {
    submitConfirmation,
    type AllowlistEntry,
    type ConfirmEventPayload
  } from '../lib/ipc';

  interface Props {
    request: ConfirmEventPayload;
    onResolved?: (approved: boolean) => void;
    onRemember?: (entry: AllowlistEntry) => void | Promise<void>;
  }

  let { request, onResolved, onRemember }: Props = $props();

  let remainingSecs = $state(20);
  let submitted = $state(false);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let intervalId: ReturnType<typeof setInterval> | null = null;

  function stopCountdown(): void {
    if (intervalId !== null) {
      clearInterval(intervalId);
      intervalId = null;
    }
  }

  function startCountdown(): void {
    stopCountdown();
    intervalId = setInterval(() => {
      if (submitted || busy) {
        return;
      }
      remainingSecs = Math.max(0, remainingSecs - 1);
      if (remainingSecs === 0) {
        stopCountdown();
        void respond(false);
      }
    }, 1000);
  }

  const totalSecs = $derived(Math.max(1, request.timeout_secs || 20));
  const progressPct = $derived(Math.max(0, Math.min(100, (remainingSecs / totalSecs) * 100)));
  const formattedArgs = $derived(JSON.stringify(request.args ?? {}, null, 2));

  const riskBadgeClass = $derived.by(() => {
    const risk = request.risk.toLowerCase();
    if (risk === 'critical' || risk === 'high') {
      return 'badge-danger';
    }
    if (risk === 'medium' || risk === 'confirm') {
      return 'badge-warning';
    }
    return 'badge-info';
  });

  const rememberEntry = $derived.by((): AllowlistEntry | null => {
    if (request.tool !== 'run_cli' || !request.args || typeof request.args !== 'object') {
      return null;
    }
    const record = request.args as Record<string, unknown>;
    if (typeof record.program !== 'string' || record.program.trim().length === 0) {
      return null;
    }
    if (record.args !== undefined) {
      if (!Array.isArray(record.args) || !record.args.every((item) => typeof item === 'string')) {
        return null;
      }
    }
    const args = record.args ? [...record.args] : [];
    return { program: record.program, args };
  });

  async function respond(approved: boolean): Promise<void> {
    if (submitted) {
      return;
    }
    stopCountdown();
    submitted = true;
    busy = true;
    errorMsg = null;
    try {
      await submitConfirmation(request.call_id, approved);
      onResolved?.(approved);
    } catch (err) {
      errorMsg = String(err);
      submitted = false;
    } finally {
      busy = false;
    }
  }

  async function handleRemember(): Promise<void> {
    if (submitted || busy || !rememberEntry) {
      return;
    }
    busy = true;
    stopCountdown();
    errorMsg = null;
    try {
      await onRemember?.(rememberEntry);
      await respond(true);
    } catch (err) {
      errorMsg = String(err);
      busy = false;
      if (!submitted && remainingSecs > 0) {
        startCountdown();
      }
    }
  }

  $effect(() => {
    const timeout = Math.max(1, request.timeout_secs || 20);
    // Reset countdown whenever a new confirmation request arrives.
    void request.call_id;
    remainingSecs = timeout;
    submitted = false;
    busy = false;
    errorMsg = null;

    startCountdown();

    return () => {
      stopCountdown();
    };
  });
</script>

<div class="modal-backdrop" role="presentation">
  <div
    class="modal-dialog"
    role="alertdialog"
    aria-modal="true"
    aria-live="assertive"
    aria-labelledby="confirm-heading"
    data-testid="confirm-popup"
  >
    <div class="row-between">
      <h2 id="confirm-heading" class="section-title">{$t('confirm.heading')}</h2>
      <span class="badge {riskBadgeClass}" data-testid="confirm-risk-badge">
        {$t('confirm.riskLabel')}: {request.risk}
      </span>
    </div>

    <div class="stack-sm">
      <div class="row-between">
        <span class="field-label">{$t('confirm.toolLabel')}</span>
        <code data-testid="confirm-tool">{request.tool}</code>
      </div>
      <div class="stack-sm">
        <span class="field-label">{$t('confirm.summaryLabel')}</span>
        <p data-testid="confirm-summary">{request.summary}</p>
      </div>
      <div class="stack-sm">
        <span class="field-label">{$t('confirm.argsLabel')}</span>
        <pre class="code-block" data-testid="confirm-args">{formattedArgs}</pre>
      </div>
    </div>

    <div class="stack-sm">
      <div class="row-between">
        <span class="field-label" data-testid="confirm-countdown-text">
          {$t('confirm.countdownLabel', { seconds: remainingSecs })}
        </span>
        <span class="badge badge-info" data-testid="confirm-voice-indicator">
          {$t('confirm.voiceIndicator')}
        </span>
      </div>
      <div class="countdown-track" aria-hidden="true">
        <div
          class="countdown-fill"
          data-testid="confirm-countdown-bar"
          style="width: {progressPct}%"
        ></div>
      </div>
    </div>

    {#if errorMsg}
      <div class="callout callout-danger">{errorMsg}</div>
    {/if}

    <div class="row-between">
      <button
        type="button"
        class="btn btn-danger"
        data-testid="confirm-deny"
        disabled={busy || submitted}
        onclick={() => respond(false)}
      >
        {$t('confirm.deny')}
      </button>

      <div class="row">
        {#if rememberEntry}
          <button
            type="button"
            class="btn"
            data-testid="confirm-remember"
            disabled={busy || submitted}
            onclick={handleRemember}
          >
            {$t('confirm.remember')}
          </button>
        {/if}
        <button
          type="button"
          class="btn btn-primary"
          data-testid="confirm-approve"
          disabled={busy || submitted}
          onclick={() => respond(true)}
        >
          {$t('confirm.approve')}
        </button>
      </div>
    </div>
  </div>
</div>
