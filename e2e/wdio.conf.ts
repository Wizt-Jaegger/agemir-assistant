import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');

const driverPort = Number(process.env.EMI_TAURI_DRIVER_PORT || '4444');
const exeExt = process.platform === 'win32' ? '.exe' : '';

function resolveAppBinary(): string {
  const override = process.env.EMI_APP_BIN;
  if (override && override.trim().length > 0) {
    return path.resolve(override);
  }
  const debugBin = path.join(repoRoot, 'target', 'debug', `agemir-assistant${exeExt}`);
  if (fs.existsSync(debugBin)) {
    return debugBin;
  }
  return path.join(repoRoot, 'target', 'release', `agemir-assistant${exeExt}`);
}

function resolveTauriDriver(): string {
  if (process.env.TAURI_DRIVER_BIN && process.env.TAURI_DRIVER_BIN.trim().length > 0) {
    return process.env.TAURI_DRIVER_BIN;
  }
  const cargoBin = path.join(os.homedir(), '.cargo', 'bin', `tauri-driver${exeExt}`);
  if (fs.existsSync(cargoBin)) {
    return cargoBin;
  }
  return `tauri-driver${exeExt}`;
}

function resolveNativeDriverArgs(): string[] {
  const override = process.env.EMI_NATIVE_DRIVER;
  if (override && override.trim().length > 0) {
    return ['--native-driver', override];
  }
  if (process.platform === 'linux') {
    return ['--native-driver', '/usr/bin/WebKitWebDriver'];
  }
  if (process.platform === 'win32') {
    return ['--native-driver', 'msedgedriver.exe'];
  }
  return [];
}

let tauriDriver: ChildProcess | null = null;
let tempConfigDir: string | null = null;
let cleanedUp = false;

function cleanup(): void {
  if (cleanedUp) {
    return;
  }
  cleanedUp = true;
  if (tauriDriver && !tauriDriver.killed) {
    if (process.platform === 'win32' && tauriDriver.pid) {
      try {
        spawnSync('taskkill', ['/T', '/F', '/PID', String(tauriDriver.pid)], {
          stdio: 'ignore'
        });
      } catch {
        tauriDriver.kill();
      }
    } else {
      tauriDriver.kill('SIGTERM');
    }
    tauriDriver = null;
  }
  if (tempConfigDir) {
    fs.rmSync(tempConfigDir, { recursive: true, force: true });
    tempConfigDir = null;
  }
}

process.on('exit', cleanup);
process.on('SIGINT', () => {
  cleanup();
  process.exit(130);
});
process.on('SIGTERM', () => {
  cleanup();
  process.exit(143);
});

async function waitForDriverReady(port: number, timeoutMs = 10_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  const statusUrl = `http://127.0.0.1:${port}/status`;
  while (Date.now() < deadline) {
    if (tauriDriver && tauriDriver.exitCode !== null) {
      throw new Error(`tauri-driver exited prematurely with code ${tauriDriver.exitCode}`);
    }
    try {
      const res = await fetch(statusUrl);
      if (res.ok) {
        return;
      }
    } catch {
      // Wait for listener startup.
    }
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
  throw new Error(`Timed out waiting for tauri-driver on ${statusUrl}`);
}

const appBinary = resolveAppBinary();

export const config = {
  runner: 'local',
  hostname: '127.0.0.1',
  port: driverPort,
  path: '/',
  specs: ['./specs/**/*.e2e.ts'],
  maxInstances: 1,
  capabilities: [
    {
      'tauri:options': {
        application: appBinary,
        // `--settings` opens the main window (which defaults to `visible: false` in tauri.conf.json).
        args: ['--simulate', '--settings']
      }
    }
  ],
  logLevel: 'warn',
  waitforTimeout: 15_000,
  connectionRetryTimeout: 60_000,
  connectionRetryCount: 1,
  framework: 'mocha',
  reporters: ['spec'],
  mochaOpts: {
    ui: 'bdd',
    timeout: 60_000
  },
  onPrepare: async () => {
    if (!fs.existsSync(appBinary)) {
      throw new Error(
        `App binary not found at ${appBinary}. Build it first with 'cargo build -p agemir-assistant' or set EMI_APP_BIN.`
      );
    }

    tempConfigDir = fs.mkdtempSync(path.join(os.tmpdir(), 'agemir-e2e-'));
    const driverBin = resolveTauriDriver();
    const args = ['--port', String(driverPort), ...resolveNativeDriverArgs()];

    tauriDriver = spawn(driverBin, args, {
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        ...process.env,
        AGEMIR_CONFIG_DIR: tempConfigDir,
        ...(process.platform === 'linux' && !process.env.WEBKIT_DISABLE_DMABUF_RENDERER
          ? { WEBKIT_DISABLE_DMABUF_RENDERER: '1' }
          : {})
      }
    });

    tauriDriver.stdout?.on('data', (chunk) => {
      process.stdout.write(`[tauri-driver] ${chunk}`);
    });
    tauriDriver.stderr?.on('data', (chunk) => {
      process.stderr.write(`[tauri-driver] ${chunk}`);
    });

    await waitForDriverReady(driverPort);
  },
  onComplete: () => {
    cleanup();
  }
};
