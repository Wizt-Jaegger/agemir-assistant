import { describe, expect, it } from 'vitest';
import { en } from '../lib/locales/en';
import { es } from '../lib/locales/es';
import { getLocale, setLocale, translate } from '../lib/i18n';

function flattenKeys(obj: Record<string, unknown>, prefix = ''): string[] {
  const keys: string[] = [];
  for (const [key, value] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (value && typeof value === 'object' && !Array.isArray(value)) {
      keys.push(...flattenKeys(value as Record<string, unknown>, path));
    } else {
      keys.push(path);
    }
  }
  return keys.sort();
}

function getValue(obj: Record<string, unknown>, path: string): unknown {
  return path.split('.').reduce<unknown>((acc, segment) => {
    if (acc && typeof acc === 'object') {
      return (acc as Record<string, unknown>)[segment];
    }
    return undefined;
  }, obj);
}

describe('i18n locales', () => {
  it('has 100% key parity between en and es with no empty strings', () => {
    const enKeys = flattenKeys(en);
    const esKeys = flattenKeys(es);

    expect(esKeys).toEqual(enKeys);
    expect(enKeys.length).toBeGreaterThan(50);

    for (const key of enKeys) {
      const enVal = getValue(en, key);
      const esVal = getValue(es, key);
      expect(typeof enVal, `en.${key} must be string`).toBe('string');
      expect(typeof esVal, `es.${key} must be string`).toBe('string');
      expect((enVal as string).trim().length, `en.${key} must be non-empty`).toBeGreaterThan(0);
      expect((esVal as string).trim().length, `es.${key} must be non-empty`).toBeGreaterThan(0);
    }
  });

  it('switches reactive locale and interpolates template parameters', () => {
    setLocale('en');
    expect(getLocale()).toBe('en');
    const enMsg = translate('en', 'wizard.stepIndicator', { current: 2, total: 9 });
    expect(enMsg).toContain('2');
    expect(enMsg).toContain('9');

    setLocale('es');
    expect(getLocale()).toBe('es');
    const esMsg = translate('es', 'wizard.stepIndicator', { current: 2, total: 9 });
    expect(esMsg).toContain('2');
    expect(esMsg).toContain('9');
    expect(esMsg).not.toBe(enMsg);

    setLocale('en');
  });
});
