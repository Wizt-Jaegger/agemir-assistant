import { render, screen } from '@testing-library/svelte';
import { describe, expect, it } from 'vitest';
import OrbOverlay from '../components/OrbOverlay.svelte';
import { setLocale } from '../lib/i18n';

describe('OrbOverlay.svelte', () => {
  it('hides when idle or muted and renders active state classes', () => {
    setLocale('en');

    const { rerender } = render(OrbOverlay, { props: { state: 'idle' } });
    expect(screen.queryByTestId('orb-overlay')).not.toBeInTheDocument();

    rerender({ state: 'muted' });
    expect(screen.queryByTestId('orb-overlay')).not.toBeInTheDocument();

    rerender({ state: 'listening' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--listening');

    rerender({ state: 'thinking' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--thinking');

    rerender({ state: 'speaking' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--speaking');

    rerender({ state: 'confirming' });
    expect(screen.getByTestId('orb-overlay')).toHaveClass('orb--confirming');
  });
});
