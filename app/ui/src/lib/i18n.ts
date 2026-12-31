import { derived, get, writable } from 'svelte/store';
import type { Language } from './ipc';
import { en, type LocaleMessages } from './locales/en';
import { es } from './locales/es';

const dictionaries: Record<Language, LocaleMessages> = { en, es };

export const locale = writable<Language>('en');

export function getLocale(): Language {
  return get(locale);
}

export function setLocale(next: Language): void {
  locale.set(next);
  if (typeof document !== 'undefined') {
    document.documentElement.lang = next;
  }
}

function lookupPath(dict: Record<string, unknown>, key: string): string | undefined {
  const result = key.split('.').reduce<unknown>((acc, segment) => {
    if (acc && typeof acc === 'object') {
      return (acc as Record<string, unknown>)[segment];
    }
    return undefined;
  }, dict);
  return typeof result === 'string' ? result : undefined;
}

export function translate(
  lang: Language,
  key: string,
  params?: Record<string, string | number>
): string {
  const template =
    lookupPath(dictionaries[lang], key) ?? lookupPath(dictionaries.en, key) ?? key;
  if (!params) {
    return template;
  }
  return template.replace(/\{\{(\w+)\}\}/g, (match, token: string) => {
    const replacement = params[token];
    return replacement !== undefined ? String(replacement) : match;
  });
}

export const t = derived(locale, ($locale) => {
  return (key: string, params?: Record<string, string | number>): string =>
    translate($locale, key, params);
});
