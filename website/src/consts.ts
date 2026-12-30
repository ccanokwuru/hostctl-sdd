/**
 * Single source of truth for site-wide URLs and branding.
 * Update these values (and `site` in astro.config.mjs) when the production
 * domain or repository location changes.
 */
export const SITE = {
  name: 'hostctl',
  title: 'hostctl — The single-binary PaaS for small Linux VPSs',
  description:
    'hostctl is a single-binary Rust CLI and socket-activated web UI that turns a 1 GB Linux VPS into a declarative, secure, self-hosted platform. Rootless Podman or Docker, native systemd units, structured Caddy routing, backups, mail, and zero idle control-plane RAM.',
  url: 'https://hostctl.dev',
  ogImage: '/og.png',
  locale: 'en_US',
  themeColor: '#070b14',
  github: 'https://github.com/ccanokwuru/hostctl-sdd',
  githubReleases: 'https://github.com/ccanokwuru/hostctl-sdd/releases',
  installScript:
    'https://raw.githubusercontent.com/ccanokwuru/hostctl-sdd/main/scripts/install-vps.sh',
  license: 'MIT',
  version: '0.1.0 · Preview',
} as const;

export const NAV_LINKS: ReadonlyArray<{ href: string; label: string }> = [
  { href: '/#features', label: 'Features' },
  { href: '/#how-it-works', label: 'How it works' },
  { href: '/#budget', label: '1 GB budget' },
  { href: '/docs/', label: 'Docs' },
  { href: '/blog/', label: 'Blog' },
];
