// Generates website/public/og.png (1200x630) from an inline SVG using sharp.
// Run with: pnpm og
import { mkdir } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import sharp from 'sharp';

const here = dirname(fileURLToPath(import.meta.url));
const outPath = resolve(here, '../public/og.png');

const svg = `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630" viewBox="0 0 1200 630">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#070b14"/>
      <stop offset="55%" stop-color="#0a1120"/>
      <stop offset="100%" stop-color="#0b1729"/>
    </linearGradient>
    <radialGradient id="glowMint" cx="0.5" cy="0.5" r="0.5">
      <stop offset="0%" stop-color="#5ee6b0" stop-opacity="0.28"/>
      <stop offset="100%" stop-color="#5ee6b0" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="glowCyan" cx="0.5" cy="0.5" r="0.5">
      <stop offset="0%" stop-color="#63c5ff" stop-opacity="0.22"/>
      <stop offset="100%" stop-color="#63c5ff" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="accent" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#5ee6b0"/>
      <stop offset="100%" stop-color="#63c5ff"/>
    </linearGradient>
    <pattern id="grid" width="44" height="44" patternUnits="userSpaceOnUse">
      <path d="M 44 0 L 0 0 0 44" fill="none" stroke="#9fb3d1" stroke-opacity="0.055" stroke-width="1"/>
    </pattern>
    <filter id="cardShadow" x="-20%" y="-20%" width="140%" height="140%">
      <feDropShadow dx="0" dy="18" stdDeviation="22" flood-color="#000000" flood-opacity="0.55"/>
    </filter>
  </defs>

  <rect width="1200" height="630" fill="url(#bg)"/>
  <rect width="1200" height="630" fill="url(#grid)"/>
  <circle cx="1030" cy="120" r="420" fill="url(#glowMint)"/>
  <circle cx="980" cy="560" r="380" fill="url(#glowCyan)"/>

  <!-- Brand -->
  <g transform="translate(64 54)">
    <g transform="scale(1.65)">
      <rect width="32" height="32" rx="8" fill="#0b1322"/>
      <rect x="0.75" y="0.75" width="30.5" height="30.5" rx="7.25" fill="none" stroke="#5ee6b0" stroke-opacity="0.28" stroke-width="1.5"/>
      <path d="M8 9.5h9.5" fill="none" stroke="#5ee6b0" stroke-width="2.6" stroke-linecap="round"/>
      <path d="M8 16h15" fill="none" stroke="#8ff3d0" stroke-width="2.6" stroke-linecap="round"/>
      <path d="M8 22.5h6.5" fill="none" stroke="#63c5ff" stroke-width="2.6" stroke-linecap="round"/>
      <circle cx="23" cy="9.5" r="2.1" fill="#5ee6b0"/>
      <circle cx="23" cy="22.5" r="2.1" fill="#63c5ff"/>
    </g>
    <text x="68" y="37" font-family="Manrope, 'Segoe UI', 'DejaVu Sans', Arial, sans-serif" font-size="34" font-weight="800" fill="#eef4ff" letter-spacing="-0.5">hostctl</text>
  </g>

  <!-- Headline -->
  <text x="64" y="220" font-family="Manrope, 'Segoe UI', 'DejaVu Sans', Arial, sans-serif" font-size="64" font-weight="800" fill="#f4f8ff" letter-spacing="-1.8">Run your stack like a platform.</text>
  <text x="64" y="296" font-family="Manrope, 'Segoe UI', 'DejaVu Sans', Arial, sans-serif" font-size="64" font-weight="800" fill="#5ee6b0" letter-spacing="-1.8">On a 1 GB VPS.</text>

  <text x="64" y="356" font-family="Manrope, 'Segoe UI', 'DejaVu Sans', Arial, sans-serif" font-size="23" font-weight="500" fill="#aebdd4">Single-binary Rust PaaS: declarative manifests, native systemd</text>
  <text x="64" y="388" font-family="Manrope, 'Segoe UI', 'DejaVu Sans', Arial, sans-serif" font-size="23" font-weight="500" fill="#aebdd4">units, safe Caddy routing, and a socket-activated Web UI.</text>

  <!-- Pills -->
  <g font-family="'JetBrains Mono', 'Cascadia Code', Consolas, 'DejaVu Sans Mono', monospace" font-size="15" font-weight="600">
    <rect x="64" y="430" width="156" height="38" rx="19" fill="#0e1a2c" stroke="#5ee6b0" stroke-opacity="0.45"/>
    <circle cx="86" cy="449" r="4.5" fill="#5ee6b0"/>
    <text x="100" y="454" fill="#b8f5dc">v0.1 preview</text>

    <rect x="232" y="430" width="190" height="38" rx="19" fill="#0e1a2c" stroke="#63c5ff" stroke-opacity="0.35"/>
    <text x="250" y="454" fill="#c5e8ff">Podman · Docker</text>

    <rect x="434" y="430" width="190" height="38" rx="19" fill="#0e1a2c" stroke="#9fb3d1" stroke-opacity="0.25"/>
    <text x="452" y="454" fill="#c8d5e8">0 MB idle UI</text>

    <rect x="636" y="430" width="166" height="38" rx="19" fill="#0e1a2c" stroke="#9fb3d1" stroke-opacity="0.25"/>
    <text x="654" y="454" fill="#c8d5e8">MIT licensed</text>
  </g>

  <!-- Url -->
  <text x="64" y="560" font-family="'JetBrains Mono', 'Cascadia Code', Consolas, 'DejaVu Sans Mono', monospace" font-size="19" font-weight="600" fill="#63c5ff">hostctl.dev</text>

  <!-- Terminal card -->
  <g filter="url(#cardShadow)" transform="translate(700 338)">
    <rect width="444" height="236" rx="18" fill="#080d18" stroke="#1f3049" stroke-width="1.5"/>
    <rect width="444" height="40" rx="18" fill="#0c1424"/>
    <rect y="22" width="444" height="18" fill="#0c1424"/>
    <circle cx="24" cy="20" r="5" fill="#ff6b6b" fill-opacity="0.8"/>
    <circle cx="42" cy="20" r="5" fill="#ffd166" fill-opacity="0.8"/>
    <circle cx="60" cy="20" r="5" fill="#5ee6b0" fill-opacity="0.8"/>
    <text x="222" y="25" text-anchor="middle" font-family="'JetBrains Mono', Consolas, 'DejaVu Sans Mono', monospace" font-size="13" fill="#7d8fa8">deploy@vps: ~</text>

    <g font-family="'JetBrains Mono', 'Cascadia Code', Consolas, 'DejaVu Sans Mono', monospace" font-size="15">
      <text x="24" y="78" fill="#5ee6b0">$</text>
      <text x="44" y="78" fill="#e6eefc">hostctl apps deploy api --tag 8f3a1c2</text>
      <text x="24" y="106" fill="#7d8fa8">deploy</text>
      <text x="92" y="106" fill="#aebdd4">pulled · restarted · healthy</text>
      <text x="24" y="140" fill="#5ee6b0">$</text>
      <text x="44" y="140" fill="#e6eefc">hostctl system sync</text>
      <text x="24" y="168" fill="#7d8fa8">caddy</text>
      <text x="92" y="168" fill="#aebdd4">validated · atomically reloaded</text>
      <text x="24" y="206" fill="#5ee6b0">✓</text>
      <text x="48" y="206" fill="#8ff3d0">UI asleep · 0 MB RSS at rest</text>
    </g>
  </g>
</svg>`;

await mkdir(dirname(outPath), { recursive: true });
const info = await sharp(Buffer.from(svg), { density: 144 })
  .resize(1200, 630)
  .png({ compressionLevel: 9 })
  .toFile(outPath);

console.log(`Generated ${outPath} (${info.width}x${info.height}, ${info.size} bytes)`);
