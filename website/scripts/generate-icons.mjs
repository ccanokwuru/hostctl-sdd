// Generates PNG app icons from src/assets/logo.svg using sharp.
// Run with: pnpm icons
import { mkdir, readFile } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import sharp from 'sharp';

const here = dirname(fileURLToPath(import.meta.url));
const publicDir = resolve(here, '../public');
const logoPath = resolve(here, '../src/assets/logo.svg');
const logo = await readFile(logoPath);

const icons = [
  { file: 'favicon-32x32.png', size: 32 },
  { file: 'apple-touch-icon.png', size: 180 },
  { file: 'icon-192.png', size: 192 },
  { file: 'icon-512.png', size: 512 },
];

await mkdir(publicDir, { recursive: true });

for (const { file, size } of icons) {
  const outPath = resolve(publicDir, file);
  const info = await sharp(logo, { density: 600 })
    .resize(size, size)
    .flatten({ background: '#0b1322' })
    .png({ compressionLevel: 9 })
    .toFile(outPath);
  console.log(`Generated ${outPath} (${info.width}x${info.height}, ${info.size} bytes)`);
}
