import assert from 'node:assert/strict';

describe('Agemir Assistant (Emi) E2E smoke', () => {
  it('renders Welcome disclaimer, switches EN -> ES, and never exposes raw API keys', async () => {
    const appShell = await $('[data-testid="app-shell"]');
    await appShell.waitForDisplayed({ timeout: 20_000 });

    // Wait for async getConfig() to resolve and render either Wizard or Settings before deciding.
    const welcomeHeading = $('[data-testid="wizard-welcome-heading"]');
    const initialSettingsHeading = $('[data-testid="settings-heading"]');
    await browser.waitUntil(
      async () =>
        (await welcomeHeading.isDisplayed()) || (await initialSettingsHeading.isDisplayed()),
      {
        timeout: 20_000,
        timeoutMsg: 'Timed out waiting for initial Wizard or Settings view after getConfig()'
      }
    );

    const simulateBadge = await $('[data-testid="simulate-badge"]');
    await simulateBadge.waitForDisplayed({ timeout: 10_000 });

    // Note: AppConfig::default().wake_variants is ["ok emi"], so fresh installs currently
    // open Settings rather than Wizard automatically; navigate to Wizard when needed.
    if (!(await welcomeHeading.isDisplayed())) {
      const navWizard = await $('[data-testid="nav-wizard"]');
      await navWizard.waitForClickable({ timeout: 10_000 });
      await navWizard.click();
    }

    const activeWelcomeHeading = await $('[data-testid="wizard-welcome-heading"]');
    await activeWelcomeHeading.waitForDisplayed({ timeout: 10_000 });
    const enHeading = await activeWelcomeHeading.getText();
    assert.match(enHeading, /Welcome to Agemir Assistant \(Emi\)/);

    const disclaimer = await $('[data-testid="wizard-local-disclaimer"]');
    await disclaimer.waitForDisplayed({ timeout: 5_000 });
    const disclaimerText = await disclaimer.getText();
    assert.match(disclaimerText, /slower/i);
    assert.match(disclaimerText, /cloud/i);

    // Step 2: switch language EN -> ES.
    const nextBtn = await $('[data-testid="wizard-next"]');
    await nextBtn.click();

    const step2 = await $('[data-testid="wizard-step-2"]');
    await step2.waitForDisplayed({ timeout: 5_000 });

    const spanishOption = await $('[data-testid="lang-option-es"]');
    await spanishOption.click();

    // Return to Step 1 and confirm the localized Welcome heading updated to Spanish.
    const backBtn = await $('[data-testid="wizard-back"]');
    await backBtn.click();

    await $('[data-testid="wizard-step-1"]').waitForDisplayed({ timeout: 5_000 });
    const esHeading = await $('[data-testid="wizard-welcome-heading"]').getText();
    assert.match(esHeading, /Bienvenido a Agemir Assistant \(Emi\)/);

    // Open Settings and verify Spanish heading + write-only API key input.
    const navSettings = await $('[data-testid="nav-settings"]');
    await navSettings.click();

    const settingsHeading = await $('[data-testid="settings-heading"]');
    await settingsHeading.waitForDisplayed({ timeout: 10_000 });
    assert.equal(await settingsHeading.getText(), 'Ajustes');

    const providerSelect = await $('[data-testid="provider-select"]');
    await providerSelect.selectByAttribute('value', 'gemini');

    const apiKeyInput = await $('[data-testid="provider-api-key-input"]');
    await apiKeyInput.waitForDisplayed({ timeout: 5_000 });
    assert.equal(await apiKeyInput.getAttribute('type'), 'password');
    assert.equal(await apiKeyInput.getValue(), '');

    const keyBadge = await $('[data-testid="provider-key-badge"]');
    await keyBadge.waitForDisplayed({ timeout: 5_000 });
    assert.equal(await keyBadge.getText(), 'No configurada');
  });
});
