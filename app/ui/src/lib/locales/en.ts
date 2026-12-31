export const en = {
  app: {
    title: 'Agemir Assistant',
    subtitle: 'Emi Voice Companion',
    navWizard: 'Setup Wizard',
    navSettings: 'Settings',
    simulateBadge: 'Simulation Mode',
    loading: 'Loading configuration...',
    loadError: 'Unable to load configuration from the daemon: {{error}}',
    previewModeNote: 'Running outside Tauri runtime; IPC actions are inactive until launched inside the desktop app.'
  },
  common: {
    back: 'Back',
    next: 'Next',
    finish: 'Finish Setup',
    save: 'Save',
    cancel: 'Cancel',
    refresh: 'Refresh',
    remove: 'Remove',
    enabled: 'Enabled',
    disabled: 'Disabled',
    yes: 'Yes',
    no: 'No',
    ok: 'OK',
    error: 'Error',
    saved: 'Saved',
    loading: 'Working...'
  },
  wizard: {
    stepIndicator: 'Step {{current}} of {{total}}',
    stepLabel: 'Setup step {{n}}',
    steps: {
      s1: 'Welcome',
      s2: 'Language',
      s3: 'Microphone',
      s4: 'Hardware',
      s5: 'Recommendation',
      s6: 'Models',
      s7: 'Wake Phrase',
      s8: 'Voice',
      s9: 'Autostart'
    },
    welcome: {
      heading: 'Welcome to Agemir Assistant (Emi)',
      description: 'Let us configure your local-first desktop voice assistant in a few guided steps.',
      disclaimerTitle: 'Honest local-mode disclaimer',
      disclaimerBody:
        'Running LLMs locally on CPU can be noticeably slower and less accurate than cloud models, especially on laptops with limited RAM. You can switch to a cloud provider anytime with explicit consent.'
    },
    language: {
      heading: 'Choose your language / Elige tu idioma',
      description: 'Updates the interface, tray menu, speech recognition, and voice output immediately.',
      english: 'English',
      englishDesc: 'Interface, wake enrollment, and voice responses in English.',
      spanish: 'Español',
      spanishDesc: 'Interfaz, frase de activación y respuestas de voz en español.'
    },
    mic: {
      heading: 'Microphone Setup',
      description: 'Select your preferred input device and verify live audio levels.',
      deviceLabel: 'Input device',
      systemDefault: 'System default microphone',
      meterLabel: 'Live microphone level',
      refreshDevices: 'Refresh devices',
      noDevices: 'No input devices reported. You can continue with the system default.',
      errorLoading: 'Failed to list microphones: {{error}}'
    },
    benchmark: {
      heading: 'Hardware Benchmark',
      description: 'Measure RAM, CPU cores, SIMD support, and memory bandwidth to pick a safe model tier.',
      runButton: 'Run Benchmark',
      running: 'Benchmarking hardware...',
      totalRam: 'Total RAM',
      availRam: 'Available RAM',
      cpuCores: 'CPU Cores',
      simd: 'SIMD Flags',
      memBw: 'Memory Bandwidth',
      tierLabel: 'Recommended Tier',
      cloudTier: 'Cloud LLM recommended',
      tier1: 'Tier 1 (6.0–9.9 GB RAM)',
      tier2: 'Tier 2 (10.0–15.9 GB RAM)',
      tier3: 'Tier 3 (16.0+ GB RAM)',
      errorRunning: 'Benchmark failed: {{error}}'
    },
    recommendation: {
      heading: 'Tier or Cloud Recommendation',
      description: 'Choose whether to run models locally or use a cloud provider.',
      cloudTitle: 'Cloud Provider Recommended',
      cloudBody:
        'Your system has less than 6.0 GB total RAM or less than 3.0 GB available RAM. Using a cloud LLM (Gemini, OpenAI, or Anthropic) is strongly recommended for reliable speed and quality. You can configure your API key and consent in Settings.',
      useCloud: 'Use Cloud Provider (configure in Settings)',
      cloudDeferredNote:
        'Local mode stays active for now. Open Settings after setup to enter an API key and approve cloud data-sharing consent.',
      useLocal: 'Keep Local Mode',
      tier1Title: 'Tier 1 — Lightweight Local',
      tier1Meta: '6.0–9.9 GB RAM · Qwen2.5 1.5B Q4_K_M + Whisper tiny',
      tier2Title: 'Tier 2 — Balanced Local',
      tier2Meta: '10.0–15.9 GB RAM · Qwen3 4B Q4_K_M + Whisper base',
      tier3Title: 'Tier 3 — High-Quality Local',
      tier3Meta: '16.0+ GB RAM · Qwen3 8B Q4_K_M + Whisper small'
    },
    models: {
      heading: 'Model Download or Local Import',
      description: 'Models are downloaded over HTTPS and SHA256-verified before activation.',
      sileroNote: 'Silero VAD ({{size}}) is bundled with the app and requires no download.',
      whisperGroup: 'Whisper Speech Recognition ({{asr}})',
      ttsGroup: 'Supertonic 3 TTS (int8)',
      llmGroup: 'Local LLM GGUF ({{tier}})',
      totalSize: 'Total download size: {{size}}',
      downloadAll: 'Download Selected Models',
      downloading: 'Downloading & verifying...',
      statusIdle: 'Ready',
      statusDownloading: 'Downloading ({{percent}}%)',
      statusVerifying: 'Verifying SHA256...',
      statusDone: 'Verified',
      statusError: 'Error',
      importHeading: 'Or import a local .gguf model',
      importLabel: 'Path to .gguf file',
      importPlaceholder: '/path/to/model.gguf',
      importButton: 'Import .gguf',
      importSuccess: 'Imported local model: {{path}}',
      importError: 'Import failed: {{error}}',
      downloadError: 'Download failed: {{error}}'
    },
    wake: {
      heading: '5-Take Wake Phrase Enrollment',
      description: 'Record five takes of "{{phrase}}" so Emi recognizes how you pronounce it.',
      phraseLabel: 'Wake phrase',
      enrollButton: 'Record 5 Takes',
      enrolling: 'Enrolling...',
      takeLabel: 'Take {{n}}',
      emptyTake: 'Not recorded yet',
      redoButton: 'Redo',
      errorEnrolling: 'Wake enrollment failed: {{error}}'
    },
    voice: {
      heading: 'Voice Output',
      description: 'Choose a voice profile and run a quick playback test.',
      voiceLabel: 'TTS Voice',
      defaultVoice: 'System / Default voice',
      customVoicePlaceholder: 'Optional preset voice name',
      testButton: 'Test voice',
      testing: 'Testing...',
      testSpoken: 'Spoken via {{backend}}',
      testError: 'Voice test failed: {{error}}'
    },
    autostart: {
      heading: 'Launch on Startup',
      description: 'Start Emi silently in your system tray whenever you sign in.',
      toggleLabel: 'Start Agemir Assistant automatically at login',
      summaryTitle: 'Ready to save',
      summaryLang: 'Language',
      summaryProvider: 'Provider',
      summaryTier: 'Model tier',
      summaryVariants: 'Wake variants',
      saveError: 'Failed to save setup: {{error}}'
    }
  },
  settings: {
    heading: 'Settings',
    subtitle: 'Manage localization, wake word tuning, LLM providers, permissions, audit log, and memory.',
    saveAll: 'Save Settings',
    savedNotice: 'Settings saved.',
    saveError: 'Failed to save settings: {{error}}',
    languageSection: 'Language',
    rerunSection: 'Re-run Setup Wizard Step',
    rerunDesc: 'Jump directly back into any onboarding step without losing your other preferences.',
    wakeSection: 'Wake Word Tuning',
    wakePhraseLabel: 'Base wake phrase',
    wakeVariantsLabel: 'Accepted wake variants (one per line)',
    wakeThresholdLabel: 'Match threshold',
    providerSection: 'LLM Provider & Credentials',
    providerLabel: 'Active provider',
    providerBaseUrlLabel: 'Base URL (optional)',
    providerModelLabel: 'Model name or local .gguf path',
    apiKeyLabel: 'API key (write-only)',
    apiKeyPlaceholder: 'Enter a new key to store or replace',
    apiKeyHelp: 'Keys are stored securely on disk and never sent back to the UI.',
    keyConfigured: 'Configured',
    keyNotConfigured: 'Not configured',
    keyNotRequired: 'Local provider (no API key required)',
    saveProviderButton: 'Save Provider',
    clearKeyButton: 'Remove Key',
    testConnectionButton: 'Test Connection',
    testingConnection: 'Testing connection...',
    providerSaved: 'Provider configuration saved.',
    keyCleared: 'Stored API key removed.',
    providerError: 'Provider update failed: {{error}}',
    providers: {
      llama: 'Local llama.cpp (.gguf)',
      ollama: 'Ollama (local HTTP)',
      openai: 'OpenAI (cloud)',
      gemini: 'Google Gemini (cloud)',
      anthropic: 'Anthropic Claude (cloud)'
    },
    allowlistSection: 'CLI Exact Allowlist (run_cli)',
    allowlistDesc: 'Commands approved with "Remember exact command". Arguments must match exactly.',
    allowlistEmpty: 'No remembered CLI commands yet.',
    auditSection: 'Audit Log (audit.jsonl)',
    auditDesc: 'Most recent 100 tool calls and safety outcomes.',
    auditEmpty: 'No audit log entries recorded yet.',
    auditCols: {
      time: 'Time',
      tool: 'Tool',
      args: 'Arguments',
      risk: 'Risk',
      confirmed: 'Confirmed',
      status: 'Status',
      duration: 'Duration'
    },
    memorySection: 'Memory Editor',
    memoryDesc: 'Edit Markdown context files injected into prompts. Secrets are automatically rejected.',
    memorySave: 'Save Memory File',
    memorySaved: 'Saved {{file}}.md.',
    memoryError: 'Failed to save {{file}}.md: {{error}}',
    memorySize: '{{current}} / {{max}} bytes',
    memoryRecentReadonly:
      'recent.md is managed automatically as a FIFO log of recent exchanges (max 10 entries / 1 KB) and cannot be edited directly here.'
  },
  consent: {
    heading: 'Cloud LLM Data Sharing Consent',
    body: 'Enabling {{provider}} sends your transcribed voice commands and your local memory context (up to 8 KB across profile.md, apps.md, notes.md, and recent.md) off this device to the cloud provider.',
    warning: 'Your API key is kept write-only on this machine and never displayed back in the UI. Do not store passwords or secrets in memory files.',
    confirm: 'I Understand & Enable Cloud',
    cancel: 'Keep Local'
  },
  confirm: {
    heading: 'Action Confirmation Required',
    toolLabel: 'Tool',
    summaryLabel: 'Summary',
    argsLabel: 'Arguments',
    riskLabel: 'Risk',
    countdownLabel: 'Auto-deny in {{seconds}}s',
    voiceIndicator: 'Voice yes/no listening',
    approve: 'Approve',
    deny: 'Deny',
    remember: 'Remember exact command'
  },
  orb: {
    listening: 'Listening',
    thinking: 'Thinking',
    speaking: 'Speaking',
    acting: 'Acting',
    confirming: 'Confirm'
  }
};

type WidenStrings<T> = {
  [K in keyof T]: T[K] extends string ? string : WidenStrings<T[K]>;
};

export type LocaleMessages = WidenStrings<typeof en>;
