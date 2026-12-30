import { defineCollection } from 'astro:content';
import { z } from 'astro/zod';
import { glob } from 'astro/loaders';
import { docsLoader } from '@astrojs/starlight/loaders';
import { docsSchema } from '@astrojs/starlight/schema';

const blog = defineCollection({
  loader: glob({ pattern: '**/*.{md,mdx}', base: './src/content/blog' }),
  schema: z.object({
    title: z.string().max(120),
    description: z.string().max(260),
    pubDate: z.coerce.date(),
    updatedDate: z.coerce.date().optional(),
    author: z.string().default('hostctl maintainers'),
    tags: z.array(z.string()).default([]),
    draft: z.boolean().default(false),
  }),
});

/**
 * Starlight docs live directly under `src/content/docs/*`.
 * IDs are prefixed with `docs/` so the public routes remain `/docs/...`
 * (and the docs home is `/docs/`), separate from the custom landing page at `/`.
 */
const docs = defineCollection({
  loader: docsLoader({
    generateId: ({ entry }) => {
      const slug = entry
        .replace(/\\/g, '/')
        .replace(/\.[^/.]+$/, '')
        .replace(/(^|\/)index$/, '');
      return slug ? `docs/${slug}` : 'docs';
    },
  }),
  schema: docsSchema(),
});

export const collections = { blog, docs };
